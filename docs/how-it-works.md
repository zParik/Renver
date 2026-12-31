[Renver](../README.md) / How it works

# How it works

1. `nvr-kms-helper` asks the kernel which planes are on screen and passes
   their buffers to the daemon as file descriptors. No pixels are copied.
   For one window, the compositor copies the window into a GPU buffer that
   the daemon made with `libgbm`, over `ext-image-copy-capture-v1`. That
   buffer reaches the daemon as a file descriptor too.
2. The daemon imports each buffer as an OpenGL texture and draws the planes,
   cursor included, into one image.
3. CUDA copies that image into an NVENC input frame, GPU to GPU. On AMD and
   Intel, OpenGL draws it into the frame of the encoder.
4. The encoder returns compressed packets, which go into a ring buffer in RAM. Old
   packets fall out once the buffer holds the configured length.
5. PipeWire delivers audio per application. Each track is encoded to AAC and
   kept in the same ring buffer.
6. With the input overlay on, `nvr-input-helper` reports the held keys and
   the daemon draws them over the image from step 2, before step 3.
7. `nvr save` copies the buffer and writes it to an MP4 on a separate thread.
   Recording continues while the file is written.
