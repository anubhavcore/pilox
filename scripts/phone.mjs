// The phone's page in a hidden Chrome at phone sizes (scripts\phone.ps1 starts it): pictures of every
// tab at 390, 320, 844 and 820 px in both themes, and per tab the text sizes, contrast under 4.5:1, cut
// text, things to press under 44 px and sideways overflow (report.json). It pairs first, with the PIN from
// the test run's deck.key, as a scanned code would. With `touch` also a try with synthetic touches: a wrong and the right PIN, a chip pressed at its edge, a swipe, a
// drag and a tap on the volume, one tap on the lock (never the second).
import {spawn} from 'node:child_process'; import fs from 'node:fs';
let [,, url, out, keyFile, mode] = process.argv; const pin = () => JSON.parse(fs.readFileSync(keyFile,'utf8')).pin; fs.mkdirSync(out,{recursive:true});
const prof = out + '/chrome'; 
const ch = spawn('C:/Program Files/Google/Chrome/Application/chrome.exe',['--headless=new','--disable-gpu','--no-first-run','--hide-scrollbars','--remote-debugging-port=0','--user-data-dir='+prof,'about:blank'],{stdio:'ignore'});
const sleep = ms => new Promise(r=>setTimeout(r,ms));
try {
  let port; for (let i=0;i<60&&!port;i++){ await sleep(100); try{ port=fs.readFileSync(prof+'/DevToolsActivePort','utf8').split('\n')[0]}catch{} }
  const t = (await (await fetch(`http://127.0.0.1:${port}/json`)).json()).find(x=>x.type==='page');
  const ws = new WebSocket(t.webSocketDebuggerUrl); await new Promise(r=>ws.onopen=r);
  let id=0; const wait={}; ws.onmessage=e=>{const m=JSON.parse(e.data); if(m.id&&wait[m.id]){wait[m.id](m);delete wait[m.id]}};
  const cdp=(method,params={})=>new Promise(r=>{const n=++id;wait[n]=r;ws.send(JSON.stringify({id:n,method,params}))});
  const ev=async e=>{const r=await cdp('Runtime.evaluate',{expression:e,awaitPromise:true,returnByValue:true}); return r.result?.result?.value ?? r.result?.exceptionDetails?.text};
  const size=(w,h)=>cdp('Emulation.setDeviceMetricsOverride',{width:w,height:h,deviceScaleFactor:2,mobile:true});
  const shot=async(n,full=true)=>{const h=full?await ev('Math.max(innerHeight,document.documentElement.scrollHeight)'):844; const w=await ev('innerWidth'); if(full) await size(w,h); await sleep(120); const r=await cdp('Page.captureScreenshot',{format:'png'}); fs.writeFileSync(`${out}/${n}.png`,Buffer.from(r.result.data,'base64')); if(full) await size(w,844)};
  await cdp('Page.enable'); await cdp('Emulation.setTouchEmulationEnabled',{enabled:true});
  const audit=`(()=>{const L=c=>{const m=c.match(/[\\d.]+/g).map(Number);return {r:m[0],g:m[1],b:m[2],a:m[3]??1}};const lum=c=>{const f=v=>{v/=255;return v<=.03928?v/12.92:((v+.055)/1.055)**2.4};return .2126*f(c.r)+.7152*f(c.g)+.0722*f(c.b)};
   const bg=e=>{const st=[];for(let n=e;n;n=n.parentElement){const s=getComputedStyle(n).backgroundColor; if(!/^rgba?/.test(s))continue; const c=L(s); if(c.a>0){st.push(c); if(c.a>=1)break}} let o={r:14,g:16,b:20}; for(const c of st.reverse()) o={r:c.r*c.a+o.r*(1-c.a),g:c.g*c.a+o.g*(1-c.a),b:c.b*c.a+o.b*(1-c.a)}; return o};
   const vis=e=>{const r=e.getBoundingClientRect();return r.width>0&&r.height>0&&e.checkVisibility({checkOpacity:true,checkVisibilityCSS:true})};
   const txt=[],small={},low=[],cut=[];const w=document.createTreeWalker(document.body,NodeFilter.SHOW_TEXT);let n;while(n=w.nextNode()){const s=n.data.trim();if(!s)continue;const e=n.parentElement;if(!vis(e)||e.closest('script,style'))continue;const c=getComputedStyle(e),f=parseFloat(c.fontSize);const k=f+'px';(small[k]??=[]).push(s.slice(0,26));
     let op=1;for(let p=e;p;p=p.parentElement)op*=parseFloat(getComputedStyle(p).opacity);const b=bg(e),fc=L(c.color);const a=fc.a*op,m={r:fc.r*a+b.r*(1-a),g:fc.g*a+b.g*(1-a),b:fc.b*a+b.b*(1-a)};const l1=lum(m),l2=lum(b),cr=(Math.max(l1,l2)+.05)/(Math.min(l1,l2)+.05);if(cr<4.5)low.push(s.slice(0,30)+' '+cr.toFixed(2)+(e.closest('[disabled],[aria-disabled=true]')?' (disabled)':''));
     if(e.scrollWidth>e.clientWidth+1&&c.overflow!=='visible')cut.push(s.slice(0,40))}
   const tap=[...document.querySelectorAll('button,a,input,textarea,[role=slider],[role=button],label')].filter(vis).map(e=>{const r=e.getBoundingClientRect();return [Math.round(r.width),Math.round(r.height),(e.getAttribute('aria-label')||e.textContent.trim()||e.placeholder||e.id).slice(0,24)]}).filter(x=>x[0]<44||x[1]<44);
   return JSON.stringify({sizes:Object.fromEntries(Object.entries(small).map(([k,v])=>[k,v.length+': '+[...new Set(v)].slice(0,9).join(' | ')])),low:[...new Set(low)],cut:[...new Set(cut)],tap:tap.map(x=>x.join('x').replace(/x([^x]*)$/,' $1')),over:document.documentElement.scrollWidth-innerWidth})})()`;
  const more = mode==='link' ? await import('./phonelink.mjs') : null, heard = more && await more.listen(url); if (heard) url = heard.url;
  const rep={}; await size(390,844); await cdp('Page.navigate',{url:url+'pair#'+pin()}); await sleep(3000);
  if (more) { await more.link({url,out,cdp,ev,sleep,keyFile,heard}); ws.close(); ch.kill(); await sleep(300); process.exit(); }
  // This PC's own name stays out of the pictures.
  await ev(`(()=>{const n=document.getElementById('kv-pc').textContent.trim();if(!n)return;const fix=()=>{const w=document.createTreeWalker(document.body,NodeFilter.SHOW_TEXT);let x;while(x=w.nextNode())if(x.data.includes(n))x.data=x.data.replaceAll(n,'My PC')};fix();new MutationObserver(fix).observe(document.body,{subtree:true,childList:true,characterData:true})})()`);
  await ev(`localStorage.setItem('pilox.theme','dark');document.querySelector('[data-theme-pick=dark]').click()`);
  for (const tab of ['home','control','apps','transfer','system']) { await ev(`document.querySelector('.dock [data-tab=${tab}]').click()`); await sleep(tab==='apps'||tab==='system'?1700:700); await shot('dark_'+tab); rep[tab]=JSON.parse(await ev(audit)); }
  await ev(`document.querySelector('[data-theme-pick=light]').click()`); await sleep(300);
  for (const tab of ['home','apps','system']) { await ev(`document.querySelector('.dock [data-tab=${tab}]').click()`); await sleep(700); await shot('light_'+tab); rep['light_'+tab]={low:JSON.parse(await ev(audit)).low}; }
  await ev(`document.querySelector('[data-theme-pick=dark]').click()`);
  await size(320,640); for (const tab of ['home','control','apps','transfer','system']) { await ev(`document.querySelector('.dock [data-tab=${tab}]').click()`); await sleep(500); await shot('w320_'+tab); const a=JSON.parse(await ev(audit)); rep['w320_'+tab]={over:a.over,cut:a.cut}; }
  await size(844,390); await ev(`document.querySelector('.dock [data-tab=home]').click()`); await sleep(400); await shot('land_home',false); await ev(`document.querySelector('.dock [data-tab=control]').click()`); await sleep(400); await shot('land_control',false); await size(820,1180); for(const t of ['home','apps','system']){await ev(`document.querySelector('.dock [data-tab=${t}]').click()`);await sleep(500);await shot('tab_'+t,false)}
  await size(390,844); await sleep(200); rep.sheets=await ev(`[...document.querySelectorAll('.sheet')].map(s=>s.id).join(' ')+' | '+[...document.querySelectorAll('header button, [aria-haspopup]')].map(b=>b.id+':'+b.getAttribute('aria-label')).join(', ')`);
  const b0=url.match(/^http:\/\/[^/]+/)[0]; await cdp('Page.navigate',{url:b0+'/pair'}); await sleep(600); let p=await ev('document.title+" "+document.body.innerText.slice(0,60)'); if(!/PIN/.test(p)){ await cdp('Page.navigate',{url:b0+'/'}); await sleep(600);} await shot('pair',false); rep.pair=JSON.parse(await ev(audit)); await ev(`localStorage.setItem('pilox.theme','light')`); await cdp('Page.reload'); await sleep(500); await ev(`document.getElementById('b').click()`); await sleep(100); await shot('pair_light',false); rep.pair_light=JSON.parse(await ev(audit)).low;
  if (mode==='touch') {
  const b1=url.match(/^http:\/\/[^/]+/)[0]; const log={push:x=>console.log(x)};
  const touch=async(type,x,y)=>cdp('Input.dispatchTouchEvent',{type,touchPoints:type==='touchEnd'?[]:[{x,y}]});
  const tap=async(x,y)=>{await touch('touchStart',x,y);await sleep(40);await touch('touchEnd');await sleep(350)};
  const key=JSON.parse(fs.readFileSync(keyFile,'utf8'));
  await cdp('Page.navigate',{url:b1+'/pair'}); await sleep(600);
  const wrong=key.pin==='111111'?'222222':'111111';
  await ev(`document.getElementById('p').value='${wrong}';document.getElementById('b').click()`); await sleep(500); log.push('wrong PIN: '+await ev(`document.getElementById('m').textContent`));
  await ev(`document.getElementById('p').value='${key.pin}';document.getElementById('b').click()`); await sleep(1800); log.push('right PIN opens: '+await ev(`document.title+' / '+(document.getElementById('status-text')||{}).textContent`));
  await cdp('Page.navigate',{url:'about:blank'}); await cdp('Page.navigate',{url:b1+'/pair#'+key.pin}); await sleep(1800); log.push('scanned code opens: '+await ev(`document.title+' / '+(document.getElementById('status-text')||{}).textContent+' / the PIN left in the address: '+/#\\d/.test(location.href)`));
  log.push('address: '+(await ev('location.pathname'))+' text: '+(await ev('document.body.innerText')).slice(0,80).replace(/\s+/g,' ')); await ev(`document.querySelector('.dock [data-tab=home]')?.click()`); for(let k=0;k<30&&!(await ev(`document.querySelectorAll('#isl-themes .tchip').length>2`));k++) await sleep(200);
  const box=async q=>JSON.parse(await ev(`JSON.stringify((r=>({x:r.x,y:r.y,w:r.width,h:r.height}))(${q}.getBoundingClientRect()))`));
  await ev(`document.getElementById('isl-themes').scrollIntoView({block:'center'})`); await sleep(200);
  let c=await box(`document.querySelectorAll('#isl-themes .tchip')[2]`); await tap(c.x+c.w/2,c.y+2); await sleep(500); log.push('chip tapped 2 px from its edge, now: '+await ev(`(document.querySelector('#isl-themes .tchip[aria-pressed=true]')||{}).textContent`));
  await ev(`document.getElementById('vol-level').scrollIntoView({block:'center'})`); await sleep(200); c=await box(`document.getElementById('vol-in')`); const v0=await ev(`document.getElementById('vol-in').value`), y0=await ev('scrollY');
  await touch('touchStart',c.x+c.w/2,c.y+c.h/2); for(let k=1;k<=8;k++){await touch('touchMove',c.x+c.w/2,c.y+c.h/2-k*12);await sleep(16)} await touch('touchEnd'); await sleep(500); log.push('swipe up over the volume: value '+v0+' -> '+await ev(`document.getElementById('vol-in').value`)+', page moved '+(await ev('scrollY')-y0)+' px');
  await sleep(300); c=await box(`document.getElementById('vol-in')`); await touch('touchStart',c.x+c.w*.3,c.y+c.h/2); for(let k=1;k<=8;k++){await touch('touchMove',c.x+c.w*(.3+k*.05),c.y+c.h/2);await sleep(16)} log.push('drag the volume to 70 %: '+await ev(`document.getElementById('vol-in').value`)); await touch('touchEnd'); await sleep(300);
  await sleep(1500); c=await box(`document.getElementById('vol-in')`); await tap(c.x+c.w*.4,c.y+c.h/2); log.push('tap the volume at 40 %: '+await ev(`document.getElementById('vol-in').value`));
  await sleep(1500); await ev(`document.getElementById('np-seek').scrollIntoView({block:'center'})`); await sleep(200); c=await box(`document.getElementById('np-seek')`); log.push('song position bar is '+Math.round(c.h)+' px high');
  await ev(`document.querySelector('.dock [data-tab=apps]').click()`); await sleep(1500); c=await box(`document.querySelector('.mxr .trk input')`); const m0=await ev(`document.querySelector('.mxr .trk input').value`); await touch('touchStart',c.x+c.w/2,c.y+c.h/2); for(let k=1;k<=8;k++){await touch('touchMove',c.x+c.w/2,c.y+c.h/2-k*12);await sleep(16)} await touch('touchEnd'); await sleep(400); log.push('swipe over an app volume: '+m0+' -> '+await ev(`document.querySelector('.mxr .trk input').value`));
  c=await box(`document.getElementById('lock-btn')`); await tap(c.x+c.w/2,c.y+c.h/2); log.push('one tap on the lock: '+await ev(`document.getElementById('toast').textContent`)); await shot('sh_toast',false);
  await ev(`document.querySelector('.dock [data-tab=system]').click()`); await sleep(600); log.push('home screen tip: '+await ev(`document.getElementById('install-hint').textContent`)); log.push('live line hidden: '+await ev(`[...document.querySelectorAll('[data-live=system]')].every(p=>p.hidden)`));
  }
  fs.writeFileSync(out+'/report.json',JSON.stringify(rep,null,1)); ws.close();
} finally { ch.kill(); }
