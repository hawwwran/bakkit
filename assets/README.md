# Bakkit assets

`bakkit-icon-approved.webp` is the approved primary icon, copied byte for byte
from the planning package (`documents/bakkit-plan-v0.4-en/bakkit-plan/assets/`).

- Dimensions: 1254 x 1254 pixels
- SHA-256: `87e81ec83ac136b4752ea17d854f1d69c6bdee952057ea044c617ba8ee69786a`

Do not regenerate, resample, crop or recolour this file.

## Exports (`icons/`)

`icons/bakkit-<size>.png` at 1024, 512, 256, 128, 64 and 32 pixels are made
from the approved icon by `scripts/export-icons` and by nothing else:

```
convert bakkit-icon-approved.webp -colorspace sRGB -filter Lanczos \
    -resize <size>x<size> -strip -define png:exclude-chunks=date,time,tIME \
    PNG24:icons/bakkit-<size>.png
```

The whole square is scaled; nothing is cropped, recoloured or added, and no
export is larger than the source. Made with ImageMagick 6.9.12-98 Q16 and
libwebp 1.3.2. `scripts/export-icons --check` exports again and compares
byte for byte; another ImageMagick may resample differently, and then the
check says so instead of passing.

## Tray icons (`tray/`)

`tray/com.hawwwran.bakkit-<state>-symbolic.svg` are the monochrome
derivatives for the tray: the basket, its documents and the shield as a
silhouette on a 16 unit grid, with a badge in the lower right corner for
every state but "backed up". They are drawn by hand as plain filled paths
in `currentColor`, which a panel replaces with its own colour; no strokes
and no masks, which not every panel's renderer knows. They are a separate
drawing and change nothing about the approved icon.

| File | Shown when |
|---|---|
| `protected` | every selected folder is backed up |
| `working` | looking through folders or sending |
| `paused` | backups are paused |
| `attention` | something needs a look: locked, a folder away, a file unreadable |
| `problem` | backups cannot go on: no access, closure pending, storage full, damage, a failure |
| `offline` | the server cannot be reached |
| `setup` | nothing to back up yet: not set up, or no folder chosen |
