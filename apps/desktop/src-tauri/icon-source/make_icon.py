"""Clean the generated icon and fit it to the macOS icon grid:
keep only the main tile (drops stray specks), smooth its edge, scale the tile
to 824 px inside a transparent 1024 px canvas. Usage: make_icon.py in.png out.png"""
import sys
import numpy as np
from PIL import Image
from scipy import ndimage as ndi

src, dst = sys.argv[1], sys.argv[2]
im = np.asarray(Image.open(src).convert("RGBA")).astype(np.float32)
mask = im[..., 3] > 128
mask = ndi.binary_opening(mask, structure=np.ones((5, 5)))          # thin specks and fringes
lab, n = ndi.label(mask)
sizes = ndi.sum(mask, lab, range(1, n + 1))
mask = lab == (1 + int(np.argmax(sizes)))                             # the tile only
mask = ndi.binary_fill_holes(mask)
mask = ndi.binary_erosion(mask, iterations=2)                         # drop dark anti-alias fringe
# colour everywhere outside the tile = nearest tile colour, so resizing cannot bleed dark edges in
idx = ndi.distance_transform_edt(~mask, return_distances=False, return_indices=True)
rgb = im[..., :3][idx[0], idx[1]]
ys, xs = np.where(mask)
y0, y1, x0, x1 = ys.min(), ys.max() + 1, xs.min(), xs.max() + 1
alpha = ndi.gaussian_filter(mask.astype(np.float32), 1.0) * 255
rgba = np.dstack([rgb, alpha]).astype(np.uint8)[y0:y1, x0:x1]
tile = Image.fromarray(rgba, "RGBA")
size = 824
tile = tile.resize((size, int(round(size * tile.height / tile.width))) if tile.width >= tile.height else (int(round(size * tile.width / tile.height)), size), Image.LANCZOS)
canvas = Image.new("RGBA", (1024, 1024), (0, 0, 0, 0))
canvas.paste(tile, ((1024 - tile.width) // 2, (1024 - tile.height) // 2), tile)
canvas.save(dst)
print("tile", tile.size, "saved", dst)
