import glob,json,statistics as s,pathlib
def decimal(v):
 return round(v,3)
def delta(x,a,b):
 return x[b]-x[a]
out={}
for mode in ('outer','deep'):
 out[mode]={}
 for build in ('b1','r1','r3','r4'):
  runs=[]
  for path in sorted(pathlib.Path('logs').glob(f'{mode}-{build}-*.log')):
   content=path.read_text()
   line=next((line for line in content.splitlines() if line.startswith('{"periodPhases"')),None)
   if not line or not content.strip().endswith('}') or 'native-headless' not in content:continue
   source=json.loads(line)
   x=source['periodPhases'][1]
   assert x['repeat']==71
   result={'preview':x['appFirstPreviewMs'],'metadata':x['appMetadataMs'],
           'clickToPost':delta(x,'click','post'),'postToMetadata':delta(x,'post','metadata'),
           'metadataToView':delta(x,'metadata','view'),'viewToSnapshot':delta(x,'view','snapshot'),
           'wasmSample':x['sampleMs'],'snapshotToSubmit':delta(x,'snapshot','submitEnd'),
           'gpuQueueSubmit':delta(x,'submitStart','submitEnd')}
   detail=x['detail']
   if detail:
    assert detail['moduleReady']<=detail['handler']<=detail['afterInit']<=detail['sceneReady']
    result.update(postToModule=detail['moduleReady']-x['post'],
                  postToHandler=detail['handler']-x['post'],
                  init=detail['afterInit']-detail['handler'],
                  createScene=detail['sceneReady']-detail['afterInit'],
                  metadataDelivery=x['metadata']-detail['sceneReady'])
    if detail.get('wasm'):
     result.update(wasmResourceDuration=detail['wasm']['duration'],wasmTransfer=detail['wasm']['transfer'])
   runs.append({'name':path.stem,'segments':{k:decimal(v) for k,v in result.items()},'evidence':source})
  if not runs:continue
  segments={k:[r['segments'][k] for r in runs if k in r['segments']] for k in runs[0]['segments']}
  out[mode][build]={'runs':runs,'summary':{k:[decimal(s.median(v)),decimal(min(v)),decimal(max(v))] for k,v in segments.items()}}
print(json.dumps(out,indent=2))
