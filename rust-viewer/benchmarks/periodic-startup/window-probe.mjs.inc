    if (process.env.ATOM3D_PERIOD_PHASES === '1') {
      const install = () => {
        const clock = () => performance.timeOrigin + performance.now();
        const Native = window.Worker;
        const canvas = document.querySelector('#scene');
        const runs = new Map();
        let current;
        window.atom3dPeriodPhases = runs;
        for (const repeat of [8,71]) {
          document.getElementById('repeat-'+repeat).addEventListener('click',()=>{
            current = {repeat, click:clock()};
            runs.set(repeat,current);
          },{capture:true});
        }
        window.Worker = class extends Native {
          constructor(url, ...options) {
            const mark = clock();
            super(url, ...options);
            if (!String(url).endsWith('xyz-worker.js') || !current) return;
            const span = this.span = current;
            span.constructionStart=mark;
            span.constructionEnd=clock();
            this.addEventListener('message', ({data}) => {
              if (data.kind==='progress' && data.done && span.metadata===undefined) {
                span.metadata=clock();
                span.detail=data._periodTrace??null;
              }
              if (data.kind==='snapshot' && span.snapshot===undefined) {
                span.snapshot=clock();
                span.sampleMs=data.sampleMs;
              }
            });
          }
          postMessage(message, ...rest) {
            if (this.span) {
              if (message.kind==='periodic') this.span.post=clock();
              if (message.kind==='view' && this.span.view===undefined) this.span.view=clock();
            }
            return super.postMessage(message, ...rest);
          }
        };
        const submit = GPUQueue.prototype.submit;
        GPUQueue.prototype.submit = function(...args) {
          const first=current&&current.snapshot!==undefined&&current.submitEnd===undefined;
          if (first) current.submitStart=clock();
          const outcome=submit.apply(this,args);
          if (first) current.submitEnd=clock();
          return outcome;
        };
        const watcher = new MutationObserver(() => {
          if (current && current.snapshot!==undefined &&
                canvas.dataset.importFirstPreviewMs && current.drawMarker===undefined) {
            current.drawMarker=clock();
            current.appFirstPreviewMs=Number(canvas.dataset.importFirstPreviewMs);
            current.appMetadataMs=Number(canvas.dataset.importCompleteMs);
          }
        });
        watcher.observe(canvas,{attributes:true,attributeFilter:['data-import-first-preview-ms']});
      };
      await js('('+install.toString()+')()');
    }
