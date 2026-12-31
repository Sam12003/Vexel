//! VEXEL: subject detection with the BiRefNet model.
//!
//! The model runs in Python (tools/vexel_select.py). If anything goes wrong,
//! these functions return `None` and the old selection method is used instead.

use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Mutex;

use photocraft_algo::segment::Sampler;
use photocraft_algo::selection::Region;
use photocraft_geom::Rect;

/// Finds the main subject inside `area`.
pub(crate) fn find(sampler: &dyn Sampler, area: Rect) -> Option<Region> {
    // The project's own tests must not depend on Python.
    if cfg!(test) {
        return None;
    }

    let width = area.width() as usize;
    let height = area.height() as usize;

    if width < 4 || height < 4 {
        return None;
    }

    // Input file: width, height, then three bytes (red, green, blue) per pixel.
    let mut bytes = Vec::with_capacity(8 + width * height * 3);
    bytes.extend_from_slice(&(width as u32).to_le_bytes());
    bytes.extend_from_slice(&(height as u32).to_le_bytes());

    for [r, g, b, a] in sampler.rgba(area) {
        // Show transparent areas to the model as white.
        for channel in [r, g, b] {
            let value = channel * a + (1.0 - a);
            bytes.push((value.clamp(0.0, 1.0) * 255.0).round() as u8);
        }
    }

    let mask = run_model(&bytes)?;

    // One byte per pixel: 0 = not selected, 255 = fully selected.
    if mask.len() != width * height || mask.iter().all(|&v| v < 8) {
        return None;
    }

    Some(Region { bbox: area, mask })
}

/// Object Selection: finds the object inside the rectangle you dragged.
pub(super) fn find_in_rect(sampler: &dyn Sampler, canvas: Rect, rect: Rect) -> Option<Region> {
    // Keep the rectangle inside the picture.
    let area = Rect::new(
        rect.x0.max(canvas.x0),
        rect.y0.max(canvas.y0),
        rect.x1.min(canvas.x1),
        rect.y1.min(canvas.y1),
    );

    if area.x1 <= area.x0 || area.y1 <= area.y0 {
        return None;
    }

    find(sampler, area)
}

/// The Python program, kept running so the model is loaded only once.
struct Worker {
    child: Child,
    send: ChildStdin,
    receive: BufReader<ChildStdout>,
}

static WORKER: Mutex<Option<Worker>> = Mutex::new(None);

/// The last picture and its mask, so hovering does not run the model again.
static LAST: Mutex<Option<(u64, Vec<u8>)>> = Mutex::new(None);

fn start_worker() -> Option<Worker> {
    // These two settings can be changed without rebuilding.
    let python = std::env::var("VEXEL_PYTHON").unwrap_or_else(|_| "python".into());
    let script = std::env::var("VEXEL_SELECT").unwrap_or_else(|_| "tools/vexel_select.py".into());

    let mut child = Command::new(python)
        .arg(script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;

    let send = child.stdin.take()?;
    let receive = BufReader::new(child.stdout.take()?);

    Some(Worker { child, send, receive })
}

/// Sends one job to the program and waits for its answer.
fn ask(worker: &mut Worker, input: &PathBuf, output: &PathBuf) -> Option<()> {
    writeln!(worker.send, "{}\t{}", input.display(), output.display()).ok()?;
    worker.send.flush().ok()?;

    loop {
        let mut line = String::new();

        if worker.receive.read_line(&mut line).ok()? == 0 {
            return None; // the program closed
        }

        // Ignore anything a library prints by itself.
        match line.trim() {
            "VEXEL OK" => return Some(()),
            "VEXEL ERROR" => return None,
            _ => {}
        }
    }
}

/// Starts the Python program early, so the model is ready before you need it.
pub(crate) fn warm_up() {
    if cfg!(test) {
        return;
    }

    static ONCE: std::sync::Once = std::sync::Once::new();

    ONCE.call_once(|| {
        std::thread::spawn(|| {
            if let Ok(mut worker) = WORKER.lock() {
                if worker.is_none() {
                    *worker = start_worker();
                }
            }
        });
    });
}

/// Returns the mask for a picture, from memory if we have just made it.
fn run_model(input_bytes: &[u8]) -> Option<Vec<u8>> {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    input_bytes.hash(&mut hasher);
    let key = hasher.finish();

    // Holding this lock also means only one job runs at a time.
    let mut worker = WORKER.lock().ok()?;

    if let Some((last_key, mask)) = LAST.lock().ok()?.as_ref() {
        if *last_key == key {
            return Some(mask.clone());
        }
    }

    if worker.is_none() {
        *worker = start_worker();
    }

    let folder = std::env::temp_dir();
    let name = format!("vexel_select_{}", std::process::id());
    let input = folder.join(format!("{name}.in"));
    let output = folder.join(format!("{name}.out"));

    std::fs::write(&input, input_bytes).ok()?;
    eprintln!("VEXEL: model is working...");

    let answered = worker.as_mut().and_then(|w| ask(w, &input, &output));

    let mask = if answered.is_some() {
        std::fs::read(&output).ok()
    } else {
        eprintln!("VEXEL: model did not run, using the old method");

        // Start a fresh program next time.
        if let Some(mut broken) = worker.take() {
            let _ = broken.child.kill();
        }
        None
    };

    let _ = std::fs::remove_file(input);
    let _ = std::fs::remove_file(output);

    if let Some(mask) = &mask {
        eprintln!("VEXEL: done");
        *LAST.lock().ok()? = Some((key, mask.clone()));
    }

    mask
}

/// Hover and click: only the piece of the model's mask under the pointer.
pub(super) fn object_at(sampler: &dyn Sampler, canvas: Rect, x: f32, y: f32) -> Option<Region> {
    let full = find(sampler, canvas)?;

    let width = canvas.width() as usize;
    let height = canvas.height() as usize;

    let px = x.floor() as i64 - i64::from(canvas.x0);
    let py = y.floor() as i64 - i64::from(canvas.y0);

    if px < 0 || py < 0 || px >= width as i64 || py >= height as i64 {
        return None;
    }

    let start = py as usize * width + px as usize;

    if full.mask[start] < 128 {
        return None; // the pointer is not on a detected object
    }

    // Spread out from the pointer to every touching selected pixel.
    let mut mask = vec![0u8; width * height];
    let mut waiting = vec![start];
    mask[start] = full.mask[start];

    let (mut left, mut top, mut right, mut bottom) = (width, height, 0, 0);

    while let Some(i) = waiting.pop() {
        let (cx, cy) = (i % width, i / width);

        (left, top) = (left.min(cx), top.min(cy));
        (right, bottom) = (right.max(cx + 1), bottom.max(cy + 1));

        // Soft edge pixels are kept, but we only spread from solid ones.
        if full.mask[i] < 128 {
            continue;
        }

        let neighbours = [
            (cx > 0).then(|| i - 1),
            (cx + 1 < width).then(|| i + 1),
            (cy > 0).then(|| i - width),
            (cy + 1 < height).then(|| i + width),
        ];

        for n in neighbours.into_iter().flatten() {
            if mask[n] == 0 && full.mask[n] > 0 {
                mask[n] = full.mask[n];
                waiting.push(n);
            }
        }
    }

    // Cut the result down to the object's own rectangle.
    let mut cropped = Vec::with_capacity((right - left) * (bottom - top));

    for row in top..bottom {
        cropped.extend_from_slice(&mask[row * width + left..row * width + right]);
    }

    let bbox = Rect::new(
        canvas.x0 + left as i32,
        canvas.y0 + top as i32,
        canvas.x0 + right as i32,
        canvas.y0 + bottom as i32,
    );

    Some(Region { bbox, mask: cropped })
}
