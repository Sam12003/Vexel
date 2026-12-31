"""VEXEL subject detection.

VEXEL starts this once and leaves it running. Each job is one line on stdin:

    INPUT<tab>OUTPUT

INPUT  : width and height (4 bytes each), then RGB bytes.
OUTPUT : one mask byte per pixel.
"""

import os
import struct
import sys

from PIL import Image, ImageFilter
from rembg import new_session, remove

# Set VEXEL_MODEL=birefnet-general-lite for a faster, less detailed model.
MODEL = os.environ.get("VEXEL_MODEL", "birefnet-general")

# A second model that redraws soft edges such as hair.
HAIR_MODEL = "hustvl/vitmatte-small-composition-1k"
HAIR_SIZE = 2048  # longest side given to the hair model


def pick_providers():
    """Use the graphics card if ONNX Runtime can, otherwise the processor."""
    import onnxruntime

    if hasattr(onnxruntime, "preload_dlls"):
        onnxruntime.preload_dlls()  # finds CUDA on Windows

    available = onnxruntime.get_available_providers()
    wanted = ["CUDAExecutionProvider", "DmlExecutionProvider", "CPUExecutionProvider"]

    return [name for name in wanted if name in available]


def load_hair_model():
    """Returns None if the extra libraries are not installed."""
    try:
        import torch
        from transformers import VitMatteForImageMatting, VitMatteImageProcessor

        device = "cuda" if torch.cuda.is_available() else "cpu"
        processor = VitMatteImageProcessor.from_pretrained(HAIR_MODEL)
        model = VitMatteForImageMatting.from_pretrained(HAIR_MODEL).to(device).eval()

        print(f"VEXEL: hair model ready on {device}", file=sys.stderr)
        return torch, processor, model, device

    except Exception as error:
        print(f"VEXEL: no hair refinement ({error})", file=sys.stderr)
        return None


def refine_hair(hair, image, mask):
    """Redraws only the band around the edge of the mask."""
    torch, processor, model, device = hair

    # Work on the part of the picture that contains the object
    box = mask.point(lambda v: 255 if v > 10 else 0).getbbox()
    if box is None:
        return mask

    margin = 40
    box = (
        max(box[0] - margin, 0),
        max(box[1] - margin, 0),
        min(box[2] + margin, image.width),
        min(box[3] + margin, image.height),
    )

    crop, rough = image.crop(box), mask.crop(box)
    full_size = crop.size

    scale = min(1.0, HAIR_SIZE / max(full_size))
    size = (max(int(full_size[0] * scale), 32), max(int(full_size[1] * scale), 32))
    crop, rough = crop.resize(size, Image.LANCZOS), rough.resize(size, Image.LANCZOS)

    # The "trimap": white = object, black = background, grey = please decide
    band = max(size) // 100 * 2 + 5
    grown = rough.filter(ImageFilter.MaxFilter(band))
    shrunk = rough.filter(ImageFilter.MinFilter(band))

    trimap = Image.new("L", size, 128)
    trimap.paste(0, mask=grown.point(lambda v: 255 if v < 20 else 0))
    trimap.paste(255, mask=shrunk.point(lambda v: 255 if v > 235 else 0))

    inputs = processor(images=crop, trimaps=trimap, return_tensors="pt").to(device)

    with torch.no_grad():
        alpha = model(**inputs).alphas[0, 0, : size[1], : size[0]]

    pixels = (alpha.clamp(0, 1) * 255).byte().cpu().numpy()

    result = mask.copy()
    result.paste(Image.fromarray(pixels, "L").resize(full_size, Image.LANCZOS), box[:2])
    return result


def make_mask(session, hair, input_path, output_path):
    # Read the picture VEXEL wrote
    with open(input_path, "rb") as file:
        width, height = struct.unpack("<II", file.read(8))
        pixels = file.read()

    image = Image.frombytes("RGB", (width, height), pixels)
    mask = remove(image, session=session, only_mask=True).convert("L")

    if hair is not None:
        try:
            mask = refine_hair(hair, image, mask)
        except Exception as error:
            print(f"VEXEL: hair refinement failed ({error})", file=sys.stderr)

    with open(output_path, "wb") as file:
        file.write(mask.tobytes())


def main():
    # Loading the models is the slow part, so it happens only once
    providers = pick_providers()
    print(f"VEXEL: loading {MODEL} using {providers[0]}", file=sys.stderr)

    session = new_session(MODEL, providers=providers)
    hair = None;

    print("VEXEL: models ready", file=sys.stderr)

    for line in sys.stdin:
        try:
            input_path, output_path = line.rstrip("\n").split("\t")
            make_mask(session, hair, input_path, output_path)
            print("VEXEL OK", flush=True)

        except Exception as error:
            print(f"VEXEL: {error}", file=sys.stderr)
            print("VEXEL ERROR", flush=True)


if __name__ == "__main__":
    main()
