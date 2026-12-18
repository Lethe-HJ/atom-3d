// Shared by the viewer's download links and workers; imported only on user intent.
// Native File objects never enter this module.
const BUNDLE_VERSION = '__ATOM3D_SAMPLE_SET__';
const DB_NAME = 'atom3d-hosted-samples-v1';
const MiB = 1024 * 1024;
const MAX_ASSET_BYTES = 384 * MiB;
const MAX_CACHE_BYTES = 512 * MiB;
const MAX_ENTRIES = 64;
// Staging is separate from the completed-cache budget. Bound all in-flight
// reservations together so a failed or cancelled download can't evict a hit
// and concurrent readers can't each stage a maximum-size file.
const MAX_STAGED_BYTES = MAX_ASSET_BYTES;
const MAX_STAGED_ENTRIES = 8;
const CHUNK_BYTES = 2 * MiB;
const MAX_PENDING = 4;
const PENDING_TTL_MS = 2 * 60 * 60 * 1000;
const LOOKUP_MS = 800;
const here = new URL('./samples/', import.meta.url);
let connection;

function samplePath(raw) {
  const url = new URL(raw, import.meta.url);
  const bundled = url.pathname.startsWith(here.pathname);
  const versioned = /^\/atom-3d\/sample-data\/(v[1-9]\d{0,3})\//.exec(url.pathname);
  if (url.origin !== here.origin || url.username || url.password || url.search || url.hash ||
      !(bundled || versioned)) {
    throw new Error('仅允许读取同源静态结构样本。');
  }
  // External files are immutable within their versioned paths.
  // Bundled bytes can change at the same URL on a single-live deployment.
  const version = bundled ? BUNDLE_VERSION : 'nginx-samples-'+versioned[1];
  return {url, key: version + ':' + url.pathname};
}

function database() {
  if (connection) return connection;
  connection = new Promise((resolve, reject) => {
    const request = indexedDB.open(DB_NAME, 1);
    request.onupgradeneeded = () => {
      request.result.createObjectStore('entries', {keyPath:'key'});
      request.result.createObjectStore('chunks', {keyPath:['generation','offset']});
    };
    request.onsuccess = () => {
      const db = request.result;
      db.onversionchange = db.onclose = () => {
        db.close();
        connection = undefined;
      };
      resolve(db);
    };
    request.onerror = () => reject(request.error);
  }).catch(() => {
    connection = undefined;
  });
  return connection;
}

async function bounded(task, ms) {
  let timer;
  try {
    return await Promise.race([
      task,
      new Promise(resolve => { timer = setTimeout(resolve, ms); }),
    ]);
  } finally {
    clearTimeout(timer);
  }
}

function transact(db, mode, work) {
  return new Promise((resolve, reject) => {
    const tx = db.transaction(['entries','chunks'], mode,
      mode === 'readwrite' ? {durability:'relaxed'} : undefined);
    let result;
    tx.oncomplete = () => resolve(result);
    tx.onabort = () => reject(tx.error ?? new Error('Cache transaction canceled'));
    work(tx.objectStore('entries'), tx.objectStore('chunks'), value => { result = value; });
  });
}

const chunkRange = generation => IDBKeyRange.bound([generation,0],
  [generation,Number.MAX_SAFE_INTEGER]);

function dropRecord(entries, chunks, item) {
  entries.delete(item.key);
  chunks.delete(chunkRange(item.generation));
}

function cachedResponse(db, key) {
  return transact(db, 'readonly', (entries, chunks, result) => {
    const lookup = entries.get(key);
    lookup.onsuccess = () => {
      const item = lookup.result;
      if (!item || item.pending) return;
      const scan = chunks.getAll(chunkRange(item.generation));
      scan.onsuccess = () => {
        const saved = scan.result;
        let received = 0;
        let valid = saved.length === item.count;
        for (const chunk of saved) {
          if (chunk.offset !== received || !(chunk.blob instanceof Blob) || !chunk.blob.size) {
            valid = false;
            break;
          }
          received += chunk.blob.size;
        }
        if (!valid || received !== item.size) return result({item});
        // Blob parts are browser-backed handles, not a whole-file ArrayBuffer.
        result({item, response:new Response(new Blob(saved.map(chunk => chunk.blob)), {
          headers:{
            'Content-Length':String(item.size),
            'Content-Type':item.type,
            'X-Atom3d-Sample-Source':'indexeddb',
          },
        })});
      };
    };
  }).then(hit => {
    if (!hit) return;
    // A full disk or concurrent eviction should not turn a readable cached Blob
    // into a network request. Update LRU in a separate, best-effort transaction.
    void transact(db, 'readwrite', (entries, chunks) => {
      const lookup = entries.get(key);
      lookup.onsuccess = () => {
        if (lookup.result?.generation !== hit.item.generation) return;
        if (hit.response) entries.put({...hit.item, used:Date.now()});
        else dropRecord(entries, chunks, hit.item);
      };
    }).catch(() => {});
    return hit.response;
  });
}

function reserve(db, item) {
  return transact(db, 'readwrite', (entries, chunks, result) => {
    const request = entries.getAll();
    request.onsuccess = () => {
      const clock = Date.now();
      const current = request.result.filter(entry => {
        // The writer owns the per-target Web Lock; another pending entry for
        // that target is therefore an interrupted write, not an active one.
        if (entry.pending && (entry.target === item.target || clock - entry.used > PENDING_TTL_MS)) {
          dropRecord(entries, chunks, entry);
          return false;
        }
        return true;
      });
      if (current.some(entry => entry.key === item.target)) return result(false);
      const staged = current.filter(entry => entry.pending);
      const bytes = staged.reduce((sum, entry) => sum + entry.size, item.size);
      if (bytes > MAX_STAGED_BYTES || staged.length >= MAX_STAGED_ENTRIES) return result(false);
      entries.put(item);
      result(true);
    };
  });
}

function writeChunk(db, item, offset, bytes) {
  return transact(db, 'readwrite', (entries, chunks, result) => {
    const guard = entries.get(item.key);
    guard.onsuccess = () => {
      if (!guard.result) return result(false); // e.g. clear was pressed during a download
      chunks.put({generation:item.generation, offset, blob:new Blob([bytes])});
      entries.put({...item, used:Date.now()});
      result(true);
    };
  });
}

function closeRecord(db, item, count) {
  return transact(db, 'readwrite', (entries, chunks) => {
    const guard = entries.get(item.key);
    guard.onsuccess = () => {
      if (!guard.result) return;
      if (!count) {
        dropRecord(entries, chunks, item);
        return;
      }
      const scan = entries.getAll();
      scan.onsuccess = () => {
        const {target, pending, ...saved} = item;
        const completed = scan.result.filter(entry => !entry.pending);
        if (completed.some(entry => entry.key === target)) {
          dropRecord(entries, chunks, item);
          return;
        }
        completed.sort((a,b) => a.used - b.used);
        let bytes = completed.reduce((sum, entry) => sum + entry.size, item.size);
        let retained = completed.length + 1;
        let i = 0;
        while (bytes > MAX_CACHE_BYTES || retained > MAX_ENTRIES) {
          const old = completed[i++];
          bytes -= old.size;
          retained--;
          dropRecord(entries, chunks, old);
        }
        // Eviction and promotion succeed or roll back together. Staging can
        // fail on a quota-limited browser without touching completed data.
        entries.put({...saved, key:target, count, used:Date.now()});
        entries.delete(item.key);
      };
    };
  });
}

function recorder(db, key, size, type) {
  const generation = crypto.randomUUID();
  const item = {key:'pending:'+generation, target:key, generation, size, type, used:Date.now(), pending:true};
  let release;
  const hold = new Promise(resolve => { release = resolve; });
  let failed = false;
  const ready = new Promise(resolve => {
    navigator.locks.request('atom3d-hosted-sample:'+key, {ifAvailable:true}, async lock => {
      if (!lock) return resolve(false);
      const accepted = await reserve(db, item).catch(() => false);
      resolve(accepted);
      if (accepted) await hold;
    }).catch(() => resolve(false));
  }).then(ok => {
    if (!ok) failed = true;
    return ok;
  });
  let buffer;
  let fill = 0;
  let count = 0;
  let offset = 0;
  let finished = false;
  const pending = new Set();

  async function queue(bytes) {
    if (pending.size >= MAX_PENDING) {
      // Do not let a slow disk make the progressive parser wait indefinitely.
      if (!await bounded(Promise.race(pending).then(() => true), 160)) failed = true;
    }
    if (failed) return;
    const position = offset;
    offset += bytes.length;
    count++;
    const task = ready.then(ok => ok && writeChunk(db, item, position, bytes))
      .catch(() => false)
      .then(ok => { if (!ok) failed = true; });
    pending.add(task);
    task.then(() => pending.delete(task));
  }

  return {
    async push(bytes) {
      for (let from = 0; !failed && from < bytes.length;) {
        buffer ??= new Uint8Array(CHUNK_BYTES);
        const count = Math.min(bytes.length - from, buffer.length - fill);
        buffer.set(bytes.subarray(from, from + count), fill);
        fill += count;
        from += count;
        if (fill === buffer.length) {
          const full = buffer;
          buffer = undefined;
          fill = 0;
          await queue(full);
        }
      }
    },
    async finish(ok) {
      if (finished) return;
      finished = true;
      try {
        if (!ok) failed = true;
        if (!failed && fill) await queue(buffer.subarray(0, fill));
        buffer = undefined;
        const accepted = await ready;
        await Promise.all(pending);
        if (accepted) await closeRecord(db, item, !failed && offset === size ? count : 0);
      } catch {
        // Cache is optional. The current network response remains usable.
        await closeRecord(db, item, 0).catch(() => {});
      } finally {
        release();
      }
    },
  };
}

function capture(db, key, network, bytes) {
  const writer = recorder(db, key, bytes,
    network.headers.get('Content-Type') || 'application/octet-stream');
  const reader = network.body.getReader();
  let received = 0;
  return new Response(new ReadableStream({
    type:'bytes',
    async pull(controller) {
      const close = () => {
        const request = controller.byobRequest;
        controller.close();
        request?.respond(0);
      };
      try {
        let next;
        do { next = await reader.read(); } while (!next.done && !next.value.byteLength);
        if (next.done) {
          await bounded(writer.finish(received === bytes), 450);
          close();
          return;
        }
        received += next.value.byteLength;
        if (received > bytes) throw new Error('样本文件长度与响应不一致。');
        try { await writer.push(next.value); }
        catch { void writer.finish(false); }
        if (received === bytes) {
          // The streaming XYZ reader intentionally stops at Content-Length.
          // Verify upstream EOF and publish the cache before releasing its
          // last chunk, instead of waiting for that reader to ask for EOF.
          let end;
          do { end = await reader.read(); } while (!end.done && !end.value.byteLength);
          if (!end.done) throw new Error('样本文件长度与响应不一致。');
          await bounded(writer.finish(true), 450);
          controller.enqueue(next.value);
          close();
        } else {
          controller.enqueue(next.value);
        }
      } catch (error) {
        void writer.finish(false);
        void reader.cancel(error).catch(() => {});
        controller.error(error);
      }
    },
    cancel(reason) {
      void writer.finish(false);
      return reader.cancel(reason);
    },
  }), {headers:network.headers});
}

export async function fetchSample(raw) {
  const {url,key} = samplePath(raw);
  const db = await bounded(database(), LOOKUP_MS);
  if (db) {
    const cached = await bounded(cachedResponse(db, key).catch(() => undefined), LOOKUP_MS);
    if (cached) return cached;
  }
  const response = await fetch(url, {redirect:'error', credentials:'omit', cache:'no-store'});
  if (!response.ok || !response.body) throw new Error('无法读取样本：HTTP ' + response.status);
  const bytes = Number(response.headers.get('Content-Length'));
  const encoding = response.headers.get('Content-Encoding');
  if (db && navigator.locks && response.status === 200 && (!encoding || encoding === 'identity') &&
      Number.isSafeInteger(bytes) && bytes > 0 && bytes <= MAX_ASSET_BYTES &&
      BUNDLE_VERSION !== '__' + 'ATOM3D_SAMPLE_SET__') {
    return capture(db, key, response, bytes);
  }
  return response;
}

export async function clearSampleCache() {
  const db = await bounded(database(), LOOKUP_MS);
  if (!db) throw new Error('浏览器未提供样本缓存。');
  await transact(db, 'readwrite', (entries,chunks) => {
    entries.clear();
    chunks.clear();
  });
}

export async function downloadSample(raw, filename) {
  const response = await fetchSample(raw);
  const size = Number(response.headers.get('Content-Length'));
  if (!Number.isSafeInteger(size) || size <= 0 || size > MAX_ASSET_BYTES) {
    await response.body.cancel();
    return false; // Use the browser download manager for unknown or oversized files.
  }
  const blob = await response.blob();
  if (!blob.size) throw new Error('样本文件为空。');
  const url = URL.createObjectURL(blob);
  const anchor = document.createElement('a');
  anchor.href = url;
  anchor.download = filename;
  anchor.click();
  setTimeout(() => URL.revokeObjectURL(url), 60_000);
  return true;
}
