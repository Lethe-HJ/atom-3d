import {fetchSample} from './sample-fetch.js';
import init, {DensityVolume} from './pkg/atom3d.js';

const FILE_LIMIT = 128 * 1024 * 1024;
const SAMPLE = '/atom-3d/sample-data/v1/CHGCAR-pyrho-Si.vasp';
let opened = false;
let volume;
let owner;
let surface;
let index;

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
  if (!volume || data.document !== owner.document || data.instance !== owner.instance) return;
  if (data.kind === 'surface') {
    if (!Number.isInteger(data.seq) || data.seq < 1 || data.seq > 0xffffffff ||
        data.seq <= (surface?.seq ?? 0)) return;
    index?.free();
    index = undefined;
    surface = {seq:data.seq};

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
      surface = {seq:data.seq, iso:data.iso, frame:data.frame, ready:true,
        pickable:DensityVolume.pick_budget_allows(positions.length/3,indices.length/3)};
      self.postMessage({kind:'surface', ...owner, seq:data.seq, iso:data.iso, positions,normals,indices,ms:performance.now()-start},
        [positions.buffer,normals.buffer,indices.buffer]);
    } catch (error) {
      self.postMessage({kind:'surface-error', ...owner, seq:data.seq, iso:data.iso, error:String(error)});
    }
    return;
  }
  // Internal opt-in protocol. The browser can ask only after its draw/owner
  // commit checks; a newer surface invalidates this index even on failure.
  if (data.kind === 'surface-ray') {
    const token = { ...owner, seq:data.seq, query:data.query };
    if (!surface?.ready || data.seq !== surface.seq) {
      self.postMessage({kind:'surface-ray-stale', ...token});
      return;
    }
    if (!surface.pickable) {
      self.postMessage({kind:'surface-ray-unavailable', ...token});
      return;
    }
    try {
      if (!(data.ray instanceof Float64Array) || data.ray.length !== 8 ||
          !data.ray.every(Number.isFinite) || !(Math.hypot(...data.ray.subarray(3,6)) > 0) ||
          data.ray[6] < 0 || data.ray[7] < data.ray[6]) throw new Error('invalid surface ray');
      let buildMs = null;
      if (!index) {
        const start = performance.now();
        if (surface.indexError !== undefined) throw new Error(surface.indexError);
        try {
          index = volume.surface_index(surface.iso, surface.frame);
        } catch (error) {
          surface.indexError = String(error);
          throw error;
        }
        buildMs = performance.now()-start;
      }
      const hit = index.hit(data.ray);
      self.postMessage({kind:'surface-hit', ...token, iso:surface.iso, hit,
        indexBytes:index.index_bytes(), buildMs}, [hit.buffer]);
    } catch (error) {
      self.postMessage({kind:'surface-ray-error', ...token, error:String(error)});
    }
  }
};
