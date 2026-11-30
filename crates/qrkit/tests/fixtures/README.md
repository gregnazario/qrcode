# Test fixtures

Binary fixtures live here so tests do not depend on an image tool at run time.

| File | What it is | Regenerate with |
|---|---|---|
| `logo.png` | 4×3 RGBA: each row is red, half-transparent green, blue, white | `cargo run -p qrkit --example make_fixture` |
| `logo-gray.jpg` | 64×48 JPEG, 1 component, solid 50% gray (128) | Pillow, see below |
| `logo-rgb.jpg` | 64×48 JPEG, 3 components (YCbCr-coded), three vertical bands: red, green, blue | Pillow, see below |
| `logo-cmyk.jpg` | 64×48 JPEG, 4 components (CMYK), solid yellow | Pillow, see below |

The JPEGs cover the colour spaces a logo file can plausibly have; the PDF
writer treats each differently. To regenerate them (Pillow):

```python
from PIL import Image
Image.new("L", (64, 48), 128).save("logo-gray.jpg", quality=95)
Image.new("CMYK", (64, 48), (0, 0, 255, 0)).save("logo-cmyk.jpg", quality=95)
im = Image.new("RGB", (64, 48))
for x in range(64):
    for y in range(48):
        im.putpixel((x, y), (255, 0, 0) if x < 21 else ((0, 255, 0) if x < 42 else (0, 0, 255)))
im.save("logo-rgb.jpg", quality=95)
```
