// The worker is created only for explicit interface work, never at startup.
import init, {InterfaceSession} from './pkg/interface.js';

const MAX_BYTES = 32 * 1024 * 1024;
let revision = 0;
let session;
let searchId;
let loadToken = 0;
let initialized;
const respond = (kind, requestId, extra = {}) => self.postMessage({kind, requestId, revision, ...extra});
const validId = x => Number.isSafeInteger(x) && x > 0;
const validFile = x => x instanceof Blob && x.size > 0 && x.size <= MAX_BYTES;

async function load(data) {
  const token = ++loadToken;
  revision = data.revision;
  searchId = undefined;
  session?.free();
  session = undefined;
  let local;
  try {
    if (!validFile(data.substrate) || !validFile(data.film)) throw Error('Both slab files must be 1–32 MiB or smaller.');
    await (initialized ??= init().catch(error => { initialized = undefined; throw error; }));
    if (token !== loadToken) return;
    local = new InterfaceSession();
    const substrateBytes = await data.substrate.arrayBuffer();
    if (token !== loadToken) return;
    const substrateSites = local.load_substrate(new Uint8Array(substrateBytes));
    // Read independently; do not materialize duplicate input files in the UI.
    const filmBytes = await data.film.arrayBuffer();
    if (token !== loadToken) return;
    const filmSites = local.load_film(new Uint8Array(filmBytes));
    session = local;
    local = undefined;
    respond('interface-loaded', data.requestId, {substrateSites, filmSites});
  } catch (error) {
    if (token === loadToken) respond('interface-error', data.requestId, {error:String(error)});
  } finally {
    local?.free();
  }
}
self.onmessage = ({data}) => {
  if (!validId(data.requestId) || !validId(data.revision)) return;
  if (data.kind === 'interface-load') {
    if (data.revision <= revision) {
      respond('interface-error',data.requestId,{error:'Interface input revision is stale.'});
      return;
    }
    void load(data);
    return;
  }
  try {
    if (!session || data.revision !== revision) throw Error('Interface input revision is stale or not loaded.');
    if (data.kind === 'interface-search') {
      searchId = undefined;
      if (!Number.isInteger(data.maxDeterminant) || data.maxDeterminant<1 || data.maxDeterminant>16
          || !Number.isFinite(data.maxStrain) || data.maxStrain<0 || data.maxStrain>0.25) {
        throw Error('Invalid determinant or strain limit.');
      }
      const report = JSON.parse(session.search(data.maxDeterminant, data.maxStrain));
      searchId = data.requestId;
      respond('interface-matches',data.requestId,{searchId,report});
    } else if (data.kind === 'interface-prepare') {
      if (searchId !== data.searchId || !Number.isInteger(data.candidateId) || data.candidateId<0 || data.candidateId>=16
          || !Number.isFinite(data.gap) || !Number.isFinite(data.padding)) {
        throw Error('Interface candidate is stale or invalid.');
      }
      const [json,bytes] = session.prepare(data.candidateId,data.gap,data.padding);
      const report=JSON.parse(json);
      if (!(bytes instanceof Uint8Array) || bytes.byteLength!==report.bytes) throw Error('Invalid interface output bytes.');
      const blob=new Blob([bytes],{type:'chemical/x-xyz'});
      respond('interface-ready',data.requestId,{searchId,report,blob});
    }
  } catch (error) {
    respond('interface-error',data.requestId,{error:String(error)});
  }
};
