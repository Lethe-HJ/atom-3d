#!/usr/bin/env python3
"""Write probe copies only. Never instrument the deployed product."""
from argparse import ArgumentParser
from pathlib import Path

HERE = Path(__file__).resolve().parent
RUNNER_TRIGGER = "    const results = [];\n    for (const repeat of [8, 71])"
AFTER_PICKS = "    const before = Number((await metrics()).snapshotSequence);"
REPORT_PHASES = """    if (process.env.ATOM3D_PERIOD_PHASES === '1') {
      const phases=await js('Array.from(atom3dPeriodPhases.values())');
      assert.equal(phases.length,2);
      for(const phase of phases) {
        for(const name of ['click','constructionStart','constructionEnd','post','metadata','view',
                          'snapshot','submitStart','submitEnd','drawMarker','appFirstPreviewMs','appMetadataMs','sampleMs']) {
          assert.ok(Number.isFinite(phase[name]),name+' absent from periodic timing probe');
        }
        assert.ok(phase.post<=phase.metadata && phase.view<=phase.snapshot && phase.snapshot<=phase.submitEnd);
      }
      console.log(JSON.stringify({periodPhases:phases,identity:results.map(r=>r.picked),drawn:results.map(r=>r.importDrawn)}));
    }
"""
WORKER_BRANCH = "  } else if (data.kind === 'periodic' || data.kind === 'crystal') {"
WORKER_TRIGGER = """      await init();
      scene = new PeriodicCrystal(data.kind === 'crystal' ? 1 : data.repeat);
      self.postMessage({
        kind: 'progress', done: true, parsed: scene.source_count(),"""
WORKER_TRACE = """      const base = performance.timeOrigin;
      const handler = base + performance.now();
      await init();
      const afterInit = base + performance.now();
      scene = new PeriodicCrystal(data.kind === 'crystal' ? 1 : data.repeat);
      const sceneReady = base + performance.now();
      const wasm = performance.getEntriesByType('resource').find(entry => entry.name.endsWith('.wasm'));
      const trace = {moduleReady:periodProbeModuleReady, handler, afterInit, sceneReady, wasm:wasm && {
        start:wasm.startTime, duration:wasm.duration, transfer:wasm.transferSize,
        encoded:wasm.encodedBodySize, protocol:wasm.nextHopProtocol
      }};
      self.postMessage({
        kind: 'progress', done: true, parsed: scene.source_count(), _periodTrace:trace,"""


def substitute(text: str, before: str, after: str) -> str:
    if text.count(before) != 1:
        raise ValueError("expected unique marker: " + before.splitlines()[0])
    return text.replace(before, after, 1)


def runner_probe(text: str) -> str:
    text = substitute(text, RUNNER_TRIGGER, (HERE / "window-probe.mjs.inc").read_text() + RUNNER_TRIGGER)
    return substitute(text, AFTER_PICKS, REPORT_PHASES + AFTER_PICKS)


def worker_probe(text: str) -> str:
    before, marker, after = text.partition(WORKER_BRANCH)
    if not marker or marker in after:
        raise ValueError("expected one periodic Worker branch")
    after = substitute(after, WORKER_TRIGGER, WORKER_TRACE)
    text = before + marker + after
    i = text.index("const ")
    return text[:i] + "const periodProbeModuleReady = performance.timeOrigin + performance.now();\n" + text[i:]


def main() -> None:
    p = ArgumentParser(description=__doc__)
    p.add_argument("type", choices=["runner", "deep-worker"])
    p.add_argument("source", type=Path)
    p.add_argument("destination", type=Path)
    args = p.parse_args()
    if args.source.resolve() == args.destination.resolve():
        p.error("destination must be separate from source")
    transform = runner_probe if args.type == "runner" else worker_probe
    output = transform(args.source.read_text(encoding="utf-8"))
    with args.destination.open("x", encoding="utf-8", newline="\n") as file:
        file.write(output)


if __name__ == "__main__":
    main()
