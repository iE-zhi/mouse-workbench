"use strict";
const el = id => document.getElementById(id);
const area=el("area"), begin=el("start"), stop=el("stop"), save=el("export"), status=el("status");
const version=1, duration=15000, limit=1000;
let started=null, events=[], timer=0;
function end(){
  clearTimeout(timer); started=null;
  stop.disabled=true; save.disabled=events.length===0;
  status.textContent="已停止："+events.length+" 条";
}
begin.onclick=()=>{
  clearTimeout(timer);
  events=[]; area.scrollLeft=600; area.scrollTop=600;
  started=performance.now(); timer=setTimeout(end,duration);
  stop.disabled=false; save.disabled=true; status.textContent="正在记录：0 条";
};
stop.onclick=end;
window.addEventListener("blur",()=>{if(started!==null)end();});
function record(e){
  if(started===null)return;
  const t=performance.now()-started;
  if(t>duration || events.length===limit){end();return;}
  const mods=(Number(e.shiftKey)|Number(e.ctrlKey)<<1|Number(e.altKey)<<2|Number(e.metaKey)<<3);
  const row={kind:e.type,t:Math.round(t*1000)/1000,mods};
  if(e.type==="wheel"){row.x=e.deltaX;row.y=e.deltaY;row.mode=e.deltaMode;}
  else{row.button=e.button;}
  events.push(row);
  if(events.length===limit)end();
  else if(events.length%10===0)status.textContent="正在记录："+events.length+" 条";
}
for(const k of ["wheel","pointerdown","pointerup","pointermove","pointercancel"]){
  area.addEventListener(k,record,{passive:true});
}
save.onclick=()=>{
  if(started!==null||!events.length)return;
  const blob=new Blob([JSON.stringify({schema:version,events},null,2)],{type:"application/json"});
  const link=document.createElement("a"); link.href=URL.createObjectURL(blob);link.download="mouse-input-sample.json";
  link.click();
  setTimeout(()=>URL.revokeObjectURL(link.href),1000);
};
