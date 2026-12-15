# Grain veil opacity 1.00 QA screenshots

Option C decision (Feunix via Nyx/Eva, Lux scope): `body::after`
grain veil opacity 0.056 -> 1.00 in `docs/design/DESIGN.md` and
`ui/src/app.css`. Grain asset unchanged, `tokens.css` byte-identical
untouched, z-index 50, `pointer-events: none`, zero double-stacking,
chrome/frame only.

- `grain-100.png`: logical 1280x800, device scale factor 1.
- `grain-125.png`: logical 1024x640, device scale factor 1.25
  (physical 1280x800).

Method: Edge headless render of the built UI from CI run 49468947792
on branch `grain-veil-opacity`. Honest label: headless built-UI
renders, not live HWND captures. Live HWND 100%/125% capture and
LTSC 19044 install-from-zero remain binding pre-release gates.
