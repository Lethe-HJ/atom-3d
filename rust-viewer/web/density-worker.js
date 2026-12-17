import {fetchSample} from './sample-fetch.js';
import init, {DensityVolume} from './pkg/atom3d.js';

const FILE_LIMIT = 128 * 1024 * 1024;
const SAMPLE = '/atom-3d/sample-data/v1/CHGCAR-pyrho-Si.vasp';
let opened = false;
let volume;
let owner;

self.onmessage = async ({data}) => {
  if (data.kind === 'open' && !opened) {
    opened = true;
    owner = {document:data.document, instance:data.instance};
    try {
      const start = performance.now();
      const source = data.sample === true ? await fetchSample(SAMPLE) : data.file;
      const size = typeof source?.size === 'number' ? source.size : Number(source?.headers.get('content-length'));
      if (!(0 < size && size <= FILE_LIMIT)) throw new Error('CHGCAR 必须非空且不超过 128 MiB。');
      const contents = await source.arrayBuffer();
      if (contents.byteLength !== size) throw new Error('CHGCAR 文件长度不匹配。');
      await init();
      volume = new DensityVolume(new Uint8Array(contents));
      const positions = volume.positions(), elements = volume.elements(), lattice = volume.lattice();
      const dims = volume.dimensions(), statistics = volume.range_and_integral();
      self.postMessage({kind:'ready', ...owner, positions, elements, lattice, dims, statistics, ms:performance.now()-start},
        [positions.buffer,elements.buffer,lattice.buffer,dims.buffer,statistics.buffer]);
    } catch (error) {
      self.postMessage({kind:'error', ...owner, error:String(error)});
    }
    return;
  }
  if (data.kind === 'surface' && volume && data.document === owner.document && data.instance === owner.instance) {
    try {
      const start=performance.now();
      const mesh=volume.surface(data.iso,data.frame);
      let positions,normals,indices;
      try {
        positions=mesh.take_positions();
        normals=mesh.take_normals();
        indices=mesh.take_indices();
      } finally {
        mesh.free();
      }
      self.postMessage({kind:'surface', ...owner, seq:data.seq, iso:data.iso, positions,normals,indices,ms:performance.now()-start},
        [positions.buffer,normals.buffer,indices.buffer]);
    } catch (error) {
      self.postMessage({kind:'surface-error', ...owner, seq:data.seq, iso:data.iso, error:String(error)});
    }
  }
};
