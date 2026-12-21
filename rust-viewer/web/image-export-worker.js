// Offscreen pixels are transferred in by the renderer, never read from the
// visible canvas here. PNG encoding consumes one bounded explicit request.
import init, { encode_png } from './pkg/image_export.js';

self.onmessage = async ({data}) => {
  self.onmessage = null;
  const {id, width, height, samples, bgra, srgb, pixels} = data ?? {};
  try {
    if (!Number.isSafeInteger(id) || id <= 0 ||
        !Number.isInteger(width) || !Number.isInteger(height) ||
        width < 1 || height < 1 || width > 8192 || height > 8192 ||
        ![1,4].includes(samples) || typeof bgra !== 'boolean' || typeof srgb !== 'boolean' ||
        !(pixels instanceof Uint8Array)) throw new Error('Invalid image export request.');
    const row = width * 4, stride = Math.ceil(row / 256) * 256;
    const padded = stride * height;
    const planes = 1 + samples + (samples > 1 ? samples : 0);
    if (row * height * (planes + 3) + padded > 224 * 1024 * 1024 ||
        (pixels.length !== padded && pixels.length !== padded + row - stride)) {
      throw new Error('Image export buffer or allocation budget exceeded.');
    }
    await init();
    const png = encode_png(width, height, samples, bgra, srgb, pixels);
    self.postMessage({kind:'png-ready', id, png}, [png.buffer]);
  } catch (error) {
    self.postMessage({kind:'png-error', id, error:String(error)});
  }
};
