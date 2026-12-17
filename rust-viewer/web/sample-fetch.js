// Only preview-relative or the dedicated same-origin static catalogue paths
// can be loaded by a sample Worker. Local files never go through fetch.
export async function fetchSample(raw) {
  const target = new URL(raw, import.meta.url);
  const here = new URL('./samples/', import.meta.url);
  if (target.origin !== (new URL(import.meta.url)).origin || target.search || target.hash
      || !(target.pathname.startsWith(here.pathname) || target.pathname.startsWith('/atom-3d/sample-data/v1/'))) {
    throw new Error('仅允许读取同源静态结构样本。');
  }
  const response = await fetch(target, {redirect:'error',credentials:'omit'});
  if (!response.ok || !response.body) throw new Error('无法读取样本：HTTP ' + response.status);
  return response;
}
