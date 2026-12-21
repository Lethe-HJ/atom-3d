// Read-only crystal detection. Keep solver loading and synchronous WASM work
// off the main UI and structure Workers. Termination is the cancellation API.
const LIMIT = 1024 * 1024;

self.onmessage = async ({data}) => {
  // Each job owns one Worker; never run a second solve in the same endpoint.
  self.onmessage = null;
  const {requestId, cifRevision, tolerance, cell} = data ?? {};
  const scope = {requestId, cifRevision};
  try {
    if (!Number.isSafeInteger(requestId) || requestId <= 0 ||
        !Number.isSafeInteger(cifRevision) || cifRevision < 0 ||
        !Number.isFinite(tolerance) || tolerance < 1e-5 || tolerance > 0.1 ||
        typeof cell !== 'string' || !cell.length || cell.length > LIMIT) {
      self.postMessage({kind:'symmetry-error', ...scope, reason:'input'});
      return;
    }
    let moyo;
    try {
      moyo = await import('./symmetry/v0.22.3/moyo_wasm.js');
      await moyo.default();
    } catch {
      self.postMessage({kind:'symmetry-error', ...scope, reason:'module'});
      return;
    }
    const result = moyo.analyze_cell(cell, tolerance, 'Standard');
    const {number, hall_number, hm_symbol, symprec} = result;
    if (!Number.isInteger(number) || number < 1 || number > 230 ||
        !Number.isInteger(hall_number) || hall_number < 1 || hall_number > 530 ||
        typeof hm_symbol !== 'string' || !hm_symbol || hm_symbol.length > 32 ||
        !Number.isFinite(symprec) || symprec <= 0) {
      throw new Error('Invalid summary');
    }
    self.postMessage({kind:'symmetry-result', ...scope, number, hall:hall_number,
      symbol:hm_symbol, actualTolerance:symprec, operations:result.operations.length});
  } catch {
    self.postMessage({kind:'symmetry-error', ...scope, reason:'solve'});
  }
};
