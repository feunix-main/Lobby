# DWM dark caption QA

Feunix decision: force the native caption dark via DWM
(`DWMWA_USE_IMMERSIVE_DARK_MODE` 20, fallback 19; caption/text/
border colors on Windows 11, graceful no-op on LTSC 19044),
instead of a custom titlebar.

`hwnd-dark-caption.png` is a real top-level window capture
(PrintWindow) from the CI windows job, not Edge headless. CI
asserts caption-band pixels are dark and the immersive call
returned Ok. Runner is Windows Server, not LTSC 19044; the
LTSC caption result is not claimed from this frame.
