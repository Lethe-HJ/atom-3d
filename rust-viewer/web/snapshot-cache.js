// Keep one exact wire snapshot in this Worker, never a hash-based guess.
// Reuse only when the viewer acknowledges the retained packet and when
// topology mode, frame generation and selection identity all still match.
export class SnapshotCache {
  previous;
  reused = 0;
  sent = 0;
  avoids(bytes, request, token, scopedKey) {
    if (request.bonds !== true || !Number.isInteger(token)) {
      this.previous = undefined;
      return false;
    }
    const saved = this.previous;
    if (saved && request.have === saved.token && saved.scopedKey === scopedKey
        && saved.mode === request.bondMode && saved.document === request.bondDocument
        && saved.policy === request.bondRevision && sameBytes(bytes,saved.bytes)) {
      this.reused += 1;
      return true;
    }
    this.previous = {bytes:bytes.slice(), token, mode:request.bondMode, document:request.bondDocument, policy:request.bondRevision, scopedKey};
    this.sent += 1;
    return false;
  }
}

function sameBytes(a,b) {
  if (a.byteLength !== b.byteLength) return false;
  let i=0;
  if (a.byteOffset%4===0 && b.byteOffset%4===0) {
    const n=a.byteLength >>> 2;
    const x=new Uint32Array(a.buffer,a.byteOffset,n);
    const y=new Uint32Array(b.buffer,b.byteOffset,n);
    for (let k=0;k<n;k++) if(x[k]!==y[k]) return false;
    i=n*4;
  }
  while(i<a.byteLength) { if(a[i]!==b[i]) return false; i++; }
  return true;
}
