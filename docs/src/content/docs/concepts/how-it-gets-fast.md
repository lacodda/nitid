---
title: How it gets fast
description: The order of operations that puts a picture on screen before the full decode finishes.
---

Speed here is not a faster decoder — it is a different order of operations:

1. The embedded EXIF thumbnail is decoded in single-digit milliseconds and drawn immediately.
2. The full image decodes on a background thread and replaces it without a flicker.
3. Neighbouring files in the folder are prefetched, so arrow keys never wait.

<!-- historical versions -->
Measured on the installed v0.48.0 with a 30-megapixel JPEG from a camera, on a
laptop's integrated graphics, from process start (the line naming the
display's profile left out):
<!-- /historical versions -->

```
nitid: typefaces read: Segoe UI Variable Text, Segoe UI, Cascadia Code, Consolas at 12.0 ms
nitid: window created at 21.0 ms
nitid: adapter chosen at 87.2 ms
nitid: device created at 127.3 ms
nitid: surface Bgra8UnormSrgb Auto, display headroom 1.00x
nitid: shader compiled at 141.2 ms
nitid: gpu ready at 167.0 ms
nitid: colour: converted to the display profile at 170.8 ms
nitid: thumbnail up at 172.8 ms
nitid: first pixels in 241.5 ms
```

The thumbnail is ready the moment the GPU is, and the first frame carries it;
the full decode of the 30 megapixels lands afterwards and replaces it in
place. Most of the time before the picture is the graphics driver starting up -
choosing the adapter and creating the device take over 100 ms of it - not work
nitid controls, which is why the order of operations matters more than decoder
benchmarks.

Run with `NITID_STARTUP_REPORT=1` to get that breakdown for your own machine.
The numbers are held to a threshold by `tests/startup.rs`, so a change that
puts a full decode back on the startup path fails the build rather than
quietly costing a tenth of a second.
