---
title: How it gets fast
description: The order of operations that puts a picture on screen before the full decode finishes.
---

Speed here is not a faster decoder — it is a different order of operations:

1. The embedded EXIF thumbnail is decoded in single-digit milliseconds and drawn immediately.
2. The full image decodes on a background thread and replaces it without a flicker.
3. Neighbouring files in the folder are prefetched, so arrow keys never wait.
4. The parts of Windows that the first picture does not need - printing, the updater's network, the sandbox - are loaded when they are first used.

<!-- historical versions -->
Measured on v0.51.0 with a 30-megapixel JPEG, on a laptop's integrated
graphics, from the moment Windows makes the process (the middle one of eleven
runs, the line naming the display's profile left out):
<!-- /historical versions -->

```
nitid: program loaded at 31.0 ms
nitid: typefaces read: Segoe UI Variable Text, Segoe UI, Cascadia Code, Consolas at 53.0 ms
nitid: window created at 70.7 ms
nitid: adapter chosen at 136.9 ms
nitid: device created at 178.3 ms
nitid: surface Bgra8UnormSrgb Auto, display headroom 1.00x
nitid: shader compiled at 191.2 ms
nitid: gpu ready at 210.6 ms
nitid: colour: no conversion needed at 219.8 ms
nitid: thumbnail up at 222.3 ms
nitid: first pixels in 247.0 ms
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
quietly costing a tenth of a second. Up to v0.50 the report began with the
program's own first instruction and left out the loading before it, which was
about 70 ms then.
