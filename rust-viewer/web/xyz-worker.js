import init, { parse_local_xyz } from './pkg/atom3d.js';

self.onmessage = async ({ data }) => {
  try {
    await init();
    const source = new Uint8Array(await data.file.arrayBuffer());
    const bytes = parse_local_xyz(source);
    self.postMessage({ bytes }, [bytes.buffer]);
  } catch (error) {
    self.postMessage({ error: String(error) });
  } finally {
    self.close();
  }
};
