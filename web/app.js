"use strict";
const $=id=>document.getElementById(id);
const call=(name,args)=>window.__TAURI__.core.invoke(name,args);
let prefs=null, saved=null, activeTab=0, current="", status=null, err="", generation=0, jobs=Promise.resolve();
let configDialogBusy=false;
// 导航图标按 names 的顺序排列，使用 24×24 坐标系。
const path=[
 "M5 9a7 7 0 0 1 14 0v6a7 7 0 0 1-14 0zM9.5 8 12 5.5 14.5 8M12 10.5v3M9.5 16 12 18.5 14.5 16",
 "M5 14a8 8 0 1 1 12 4m-9-5a4.5 4.5 0 1 1 7 3m-3-3 3 9 1-4 4-1z",
 "M12 2a4 4 0 1 0 .01 0M4 10a4 4 0 1 0 .01 0M20 10a4 4 0 1 0 .01 0M12 17a3 3 0 1 0 .01 0",
 "M2 6h20v12H2zM5 9h1m3 0h1m3 0h1m3 0h1M5 12h1m3 0h1m3 0h1m3 0h1M8 15h8",
 "M5 3h14v18H5zM9 7h1m4 0h1m-6 4h1m4 0h1m-6 4h6",
 "M10 3h4l1 3 3-1 2 3-2 3 2 3-2 3-3-1-1 4h-4l-1-4-3 1-2-3 2-3-2-3 2-3 3 1zM12 9a2.5 2.5 0 1 0 .01 0"
];
const names=[["Scroll","滚动"],["Mouse","鼠标"],["Buttons","按键"],["Keyboard","键盘"],["Exception","例外"],["Settings","设置"]];
const t=(en,zh)=>prefs?.locale==="zh"?zh:en;
function el(tag,label,cls){const e=document.createElement(tag);if(label!==undefined)e.textContent=label;if(cls)e.className=cls;return e;}
function svg(d){const ns="http://www.w3.org/2000/svg",s=document.createElementNS(ns,"svg"),p=document.createElementNS(ns,"path");s.setAttribute("viewBox","0 0 24 24");s.setAttribute("class","icon");s.setAttribute("aria-hidden","true");p.setAttribute("d",d);s.append(p);return s;}
function button(label,action){const b=el("button",label);b.type="button";b.onclick=action;return b;}
function group(label){const f=el("fieldset");f.append(el("legend",label));return f;}
function hint(label){return el("p",label,"hint");}
function announce(msg){err=msg;$("error").textContent=msg;}
function save(next){
  prefs=next;
  const turn=++generation;
  jobs=jobs.catch(()=>{}).then(()=>{if(turn===generation)return call("save_preferences",{next}).then(()=>{saved=next;});}).then(()=>{
    if(turn===generation)announce("");
  }).catch(e=>{if(turn===generation){prefs=saved;render();announce(String(e));}});
}
function rules(){return prefs.profiles[current]??prefs.global;}
// 预览读取实际生效分类；未启用的应用本地草稿不参与。
function effectiveScroll(preferences,bundle){
  const profile=preferences.profiles[bundle];
  return profile&&!profile.inherit_scroll?profile:preferences.global;
}
function patch(key,value){
  const updated={...rules(),[key]:value};
  save(current?{...prefs,profiles:{...prefs.profiles,[current]:updated}}:{...prefs,global:updated});
}
function check(name,key){
  const l=el("label",undefined,"row"), x=el("input");x.type="checkbox";x.checked=rules()[key];x.onchange=()=>patch(key,x.checked);l.append(x,el("span",name));return l;
}
function slider(label,key,min,max,step,unit=""){
  const r=el("div",undefined,"slider"),l=el("label",label),x=el("input"),o=el("output",String(rules()[key])+unit);
  l.htmlFor=x.id="slider-"+key;x.type="range";x.min=min;x.max=max;x.step=step;x.value=rules()[key];
  x.oninput=()=>{o.value=x.value+unit;patch(key,Number(x.value));refreshGraph();};r.append(l,x,o);return r;
}
function refreshGraph(){
  const s=$("response-graph");if(!s)return;
  const {duration,speed:gain,smooth:m,brake_point:brake}=effectiveScroll(prefs,current),b=brake/100;
  const p=s.querySelector("path");
  p.setAttribute("d",Array.from({length:26},(_,i)=>{
    const v=i/25,u=v<=b?v:b+(1-b)*(1-Math.pow(1-(v-b)/(1-b),3))/3;
    const x=17+(Math.min(duration,350)/350)*255*i/25,y=77-Math.min(62,16*gain)*(m?u/(b+(1-b)/3):i>0?1:0);
    return (i?"L ":"M ")+x+" "+y;
  }).join(" "));
}
function graph(){
  const ns="http://www.w3.org/2000/svg",s=document.createElementNS(ns,"svg"),g=document.createElementNS(ns,"line"),p=document.createElementNS(ns,"path");
  s.id="response-graph";s.setAttribute("viewBox","0 0 300 84");s.setAttribute("class","chart");s.setAttribute("role","img");s.setAttribute("aria-label",t("Cumulative movement preview","累计位移预览"));
  [["x1","17"],["y1","77"],["x2","283"],["y2","77"],["stroke","var(--line)"]].forEach(([k,v])=>g.setAttribute(k,v));
  p.setAttribute("stroke","var(--graph)");p.setAttribute("stroke-width","2");p.setAttribute("fill","none");s.append(g,p);return s;
}
function scroll(){
  const f=group(t("Physical V Scroll","物理垂直滚动")),h=group(t("Physical H Scroll","物理水平滚动")),m=group(t("Modified V Scroll","修饰键垂直滚动"));
  f.append(graph(),hint(t("Cumulative movement preview","累计位移预览")),
   slider(t("Duration","持续时间"),"duration",25,350,1," ms"),slider(t("Speed","速度"),"speed",.25,4,.05,"×"),
   slider(t("Acceleration","加速度"),"acceleration",0,3,.1),slider(t("Brake point","刹车点"),"brake_point",0,80,1,"%"));
  const split=el("div",undefined,"split");split.append(check(t("Smooth scroll","平滑滚动"),"smooth"),check(t("Vertical dir invert","垂直反向"),"invert_vertical"),check(t("Pixel output (software)","像素滚动（软件）"),"wheel_pixels"),check(t("Scroll to raise window","滚动时将指针下的窗口置前"),"scroll_raise"));f.append(split);
  split.onchange=()=>refreshGraph();
  h.append(slider(t("Horizontal scroll speed","水平滚动速度"),"horizontal_gain",.25,4,.05,"×"),check(t("Horizontal dir invert","水平反向"),"invert_horizontal"),modifierRoutes(true),hint(t("Only discrete horizontal events. This setting cannot identify a specific thumbwheel.","仅匹配离散水平滚轮输入，不能识别特定设备的拇指轮。")));
  m.append(check(t("Shift to H scroll","按住 Shift 水平滚动"),"shift_horizontal"),check(t("Command to fast scroll","按住 Command 加速滚动"),"fast_command"),check(t("Control + wheel: page zoom","Control 滚轮：页面缩放"),"ctrl_zoom"),slider(t("Fast-scroll gain","修饰键速度倍率"),"fast_gain",1,8,.25,"×"));
  const pre=group(t("Effective wheel rule preview","生效滚轮规则预览")),o=el("output");
  pre.dataset.effectivePreview="true";
  const [directionLabel,direction]=choice(t("One notch","一格方向"),[
    ["up",t("Up","向上")],["down",t("Down","向下")],["left",t("Left","向左")],["right",t("Right","向右")],
  ]);
  const [previewMods,readPreviewMods]=modEditor();
  pre.append(directionLabel,previewMods,button(t("Show rule output","查看规则输出"),async()=>{
    try{
      const [x,y]={up:[0,1],down:[0,-1],left:[1,0],right:[-1,0]}[direction.value];
      const bundle=current,mods=readPreviewMods();
      await jobs;
      const r=await call("preview_wheel",{bundle,x,y,mods});
      const out=r.kind==="preserve"?t("Keep original scroll","保留原滚动"):r.kind==="zoom"?
        (r.increase?t("Zoom in","页面放大"):t("Zoom out","页面缩小")):
        (r.kind==="lines"||r.kind==="fractional_lines"?t("Lines","行"):t("Pixels","像素"))+": X "+r.x+", Y "+r.y+(r.duration_ms?" · "+r.duration_ms+" ms":"")+(r.kind==="fractional_lines"?t(" (accumulates)","（累计满行后输出）"):"");
      o.textContent=out+(r.consumed?t(" · modifiers used: "," · 已消耗修饰键：")+modifierText(r.consumed):"");
    }catch(e){announce(String(e));}
  }),o,hint(t("Simulated output only; no system input is sent.","仅预览规则，不向系统发送输入。")));
  const [policy,hw]=choice(t("Logitech hardware Hi-Res","罗技硬件高分辨率"),[["default",t("Restore device baseline","还原设备初始模式")],["on",t("Enable","开启")],["off",t("Disable","关闭")]]);
  hw.value=rules().hardware_hires===null?"default":rules().hardware_hires?"on":"off";
  hw.onchange=()=>patch("hardware_hires",hw.value==="default"?null:hw.value==="on");
  m.append(policy,hint(t("To activate hardware rules, select a device in the Mouse tab.","硬件规则须先在「鼠标」页选定一个设备并启用。")),modifierRoutes(),hint(t("Page zoom uses the app’s Command + plus/minus shortcuts. Pixel output does not change the hardware wheel mode.","页面缩放发送应用的 Command 加减快捷键；像素输出不会改硬件滚轮模式。")));
  const pan=group(t("Drag panning","拖动平移"));
  pan.append(slider(t("Pan speed","平移速度"),"pan_gain",.25,4,.05,"×"),check(t("Reverse panning","反向平移"),"pan_invert"),
   hint(t("Assign Drag panning to a mouse button under Buttons.","在「按键」里给一个按钮绑定拖动平移。")));
  return [f,h,m,pre,...thumbRoutePreview(),pan];
}
function thumbRoutePreview(){
  const f=group(t("Dedicated thumbwheel rules","专用拇指轮规则"));
  const effective=group(t("Effective thumbwheel preview","生效拇指轮规则预览"));
  effective.dataset.effectivePreview="true";
  const names=[["ignore",t("No action","无动作")],["horizontal",t("Horizontal scrolling","水平滚动")],
    ["vertical",t("Vertical scrolling","纵向滚动")],["zoom_in",t("Zoom in","放大")],["zoom_out",t("Zoom out","缩小")]];
  const cfg=rules().thumb??{negative:"ignore",positive:"ignore",threshold:120};
  const [nl,n]=choice(t("Negative movement","负方向"),names);
  const [pl,p]=choice(t("Positive movement","正方向"),names);
  n.value=cfg.negative;p.value=cfg.positive;
  const limiter=el("label",t("Units per step","每步设备位移"),"row"),threshold=el("input");
  threshold.type="number";threshold.required=true;threshold.min=1;threshold.max=32767;threshold.step=1;threshold.value=cfg.threshold;
  limiter.append(threshold);
  const set=()=>{if(threshold.checkValidity())patch("thumb",{negative:n.value,positive:p.value,threshold:Number(threshold.value)});};
  n.onchange=p.onchange=threshold.onchange=set;
  const result=el("output"),preview=(name,sign)=>button(name,async()=>{
    const bundle=current;
    try{
      await jobs;
      const delta=(effectiveScroll(saved,bundle).thumb?.threshold??120)*sign;
      const r=await call("preview_thumb",{bundle,delta});
      result.textContent=(names.find(x=>x[0]===r.action)?.[1]??r.action)+" × "+r.steps;
    }catch(e){result.textContent=String(e);}
  });
  f.append(nl,pl,limiter,hint(t("The Mouse tab can start a short trial on an already-routed device. Saving rules does not activate it.","可到「鼠标」页试用已处于设备事件模式的拇指轮。保存规则不会自动启用。")));
  effective.append(preview(t("Preview negative","预览负方向"),-1),preview(t("Preview positive","预览正方向"),1),result,
    hint(t("Uses one step of the active threshold and sends no system input.","按当前生效阈值模拟一步，不发送系统输入。")));
  return [f,effective];
}
function modifierRoutes(horizontal=false){
  const f=group(horizontal?t("Modified H Scroll","修饰键水平滚动"):t("Custom modifier combinations","自定义滚轮组合"));
  const field=horizontal?"horizontal_routes":"wheel_routes";
  const labels=[horizontal?["vertical",t("Vertical","垂直滚动")]:["horizontal",t("Horizontal","水平滚动")],["zoom",t("Zoom","页面缩放")],["multiply",t("Speed multiplier","速度倍率")],["pass",t("Pass through","完全透传")]];
  const list=rules()[field]??[];
  for(const [i,r] of list.entries()){
    const row=el("div",undefined,"binding");
    row.append(el("span",(modifierText(r.mods)||t("No modifier","无修饰键"))+" → "+(labels.find(([key])=>key===r.action)?.[1]??r.action)),
      button(t("Remove","移除"),()=>{patch(field,list.filter((_,j)=>i!==j));render();}));
    f.append(row);
  }
  const [mods,readMods]=modEditor(),[a,action]=choice(t("Action","动作"),labels);
  const gain=el("input");gain.type="number";gain.value="1";gain.min=".25";gain.max="8";gain.step=".05";
  const g=el("label",t(" Speed multiplier "," 速度倍率 "),"row");g.append(gain);
  f.append(mods,a,g,button(t("Save combination","保存组合"),()=>{
    const mask=readMods();
    if(!gain.checkValidity())return;
    patch(field,[...list.filter(r=>r.mods!==mask),{mods:mask,action:action.value,gain:Number(gain.value)}]);render();
  }),hint(t("Exact combination, before the presets above.","精确匹配整组修饰键，优先于上面的预设。")));
  return f;
}
function extendedDpi(deviceId){
  const row=el("div"),out=el("output"),controls=el("div");
  const choices=result=>result?.Ok
    ? result.Ok.values.slice(0,12).join(", ")+(result.Ok.values.length>12?"…":"")+
      result.Ok.ranges.map(([lo,hi,step])=>" · "+lo+"–"+hi+t(" step "," 步进 ")+step).join("")
    : t("options unavailable","可选值未读到");
  const label=([dpi,fallback])=>dpi+" DPI"+(fallback?t(" (device default)","（设备默认）"):"");
  const show=r=>{
    out.textContent=" X "+label(r.x)+" ("+choices(r.choices_x)+")"+(r.y?" · Y "+label(r.y)+" ("+choices(r.choices_y)+")":"")+
      (r.lift_off==null?"":" · "+t("Lift-off","抬升距离")+" "+[t("Low","低"),t("Medium","中"),t("High","高")][r.lift_off]);
    controls.replaceChildren();
    if(!r.choices_x?.Ok||(r.y&&!r.choices_y?.Ok))return;
    const target=(axis,current)=>{
      const field=el("input");field.type="number";field.required=true;field.min=1;field.max=57343;field.step=1;field.value=current;
      const caption=el("label",axis+" DPI ","row");caption.append(field);controls.append(caption);return field;
    };
    const x=target("X",r.x[0]),y=r.y?target("Y",r.y[0]):null;
    let lift=null;
    if(r.lift_off!=null){
      const [caption,field]=choice(t("Lift-off distance","抬升距离"),[["",t("Keep current","保持当前")],
        [0,t("Low","低")],[1,t("Medium","中")],[2,t("High","高")]]);
      lift=field;controls.append(caption);
    }
    const apply=button(t("Apply to this mouse","应用到此鼠标"),async()=>{
      if(!x.checkValidity()||(y&&!y.checkValidity()))return;
      apply.disabled=read.disabled=true;try{
        const updated=await call("logitech_extended_dpi",{deviceId,desired:{x:Number(x.value),y:y?Number(y.value):null,lift_off:lift&&lift.value!==""?Number(lift.value):null,expected:{x:r.x,y:r.y,lift_off:r.lift_off}}});
        show(updated);announce(t("DPI read back from device","设备已回读 DPI"));
      }catch(e){out.textContent=String(e);}finally{apply.disabled=read.disabled=false;}
    });
    controls.append(apply,hint(t("Host mode only. Keep current leaves the lift-off level unchanged.","只在主机模式下应用；选择「保持当前」不会改变抬升档位。")));
  };
  const read=button(t("Read extended DPI","读取扩展 DPI"),async()=>{
    read.disabled=true;
    try{show(await call("logitech_extended_dpi",{deviceId,desired:null}));}
    catch(e){out.textContent=String(e);controls.replaceChildren();}finally{read.disabled=false;}
  });
  row.append(read,out,controls);return row;
}
function dpiControls(deviceId){
  const box=el("div"),result=el("p",undefined,"hint");
  const show=info=>{
    result.textContent=t("Current DPI: ","当前 DPI：")+info.current;
    const dpi=el("input");dpi.type="number";dpi.min=1;dpi.max=57343;dpi.step=1;dpi.value=info.current;
    const label=el("label",t("DPI to set","目标 DPI"),"row");label.append(dpi);
    const hintLine=hint(t("Supported: ","支持：")+info.values.join(", ")+(info.range?" · "+info.range[0]+"–"+info.range[1]+t(" step "," 步进 ")+info.range[2]:""));
    const apply=button(t("Apply DPI to this mouse","应用 DPI 到此鼠标"),async()=>{
      if(!dpi.checkValidity())return;
      apply.disabled=true;try{show(await call("logitech_dpi",{deviceId,target:Number(dpi.value)}));}
      catch(e){result.textContent=String(e);}finally{apply.disabled=false;}
    });
    controls.replaceChildren(label,hintLine,apply);
  };
  const controls=el("div"),read=button(t("Read DPI settings","读取 DPI 设置"),async()=>{
    read.disabled=true;try{show(await call("logitech_dpi",{deviceId,target:null}));}
    catch(e){result.textContent=String(e);}finally{read.disabled=false;}
  });
  box.append(read,result,controls);return box;
}
function hardwareWheel(deviceId, enhanced){
  const section=group(enhanced?t("SmartShift and wheel mode","SmartShift 与滚轮模式"):t("Hardware high resolution","硬件高分辨率"));
  const status=el("p",undefined,"hint"),controls=el("div");
  const command=enhanced?"logitech_smartshift":"logitech_hires";
  const show=current=>{
    controls.replaceChildren();
    if(enhanced){
      const [label,mode]=choice(t("Wheel mode","滚轮模式"),[["",t("Unchanged","保持当前")],["free_spin",t("Free spin","自由滚动")],["ratchet",t("Ratchet","段落滚动")]]);
      const text=el("input");text.type="number";text.placeholder=String(current.threshold);text.min=1;text.max=255;
      const thresh=el("label",t("Threshold: 1–50, or 255 to lock ratchet","阈值：1–50，或 255 锁定段落模式"),"row");thresh.append(text);
      status.textContent=(current.mode==="ratchet"?t("Ratchet","段落滚动"):t("Free spin","自由滚动"))+" · "+t("threshold ","阈值 ")+current.threshold;
      const torque=el("input");torque.type="number";torque.min=1;torque.max=100;torque.step=1;
      torque.placeholder=String(current.torque??"");torque.disabled=current.torque===null;
      const torqueLabel=el("label",t("Ratchet resistance: 1–100","段落阻力：1–100"),"row");torqueLabel.append(torque);
      const apply=button(t("Apply to this wheel","应用到此滚轮"),async()=>{
        apply.disabled=true;try{show(await call(command,{deviceId,change:{mode:mode.value||null,threshold:text.value===""?null:Number(text.value),torque:torque.disabled||torque.value===""?null:Number(torque.value)}}));}
        catch(e){status.textContent=String(e);}finally{apply.disabled=false;}
      });
      controls.append(label,thresh);if(!torque.disabled)controls.append(torqueLabel);controls.append(apply);
    }else{
      status.textContent=(current.enabled?t("Enabled","已启用"):t("Disabled","已关闭"))+" · "+current.multiplier+"×";
      const apply=button(current.enabled?t("Disable hardware Hi-Res","关闭硬件高分辨率"):t("Enable hardware Hi-Res","启用硬件高分辨率"),async()=>{
        apply.disabled=true;try{show(await call(command,{deviceId,target:!current.enabled}));}
        catch(e){status.textContent=String(e);}finally{apply.disabled=false;}
      });
      controls.append(apply);
    }
  };
  section.append(button(t("Read wheel settings","读取滚轮设置"),async()=>{
    try{show(await call(command,enhanced?{deviceId,change:null}:{deviceId,target:null}));}
    catch(e){status.textContent=String(e);}
  }),status,controls);
  if(enhanced){
    const active=el("p",undefined,"hint");
    const refresh=async()=>{
      try{active.textContent=(await call("ratchet_device"))===deviceId?t("Selected for gesture toggles","手势切换已选择此鼠标"):t("Not selected for gestures","未选择为手势切换目标");}
      catch(e){active.textContent=String(e);}
    };
    const select=async id=>{
      try{await call("select_ratchet_device",{deviceId:id});await refresh();}
      catch(e){active.textContent=String(e);}
    };
    section.append(button(t("Use this wheel for gestures","用手势切换此滚轮"),()=>select(deviceId)),
      button(t("Clear gesture target","清除手势目标"),()=>select(null)),active);
    refresh();
  }
  if(!enhanced){
    const policy=el("p",undefined,"hint");
    const refresh=async()=>{
      try{
        const s=await call("app_hires_status");
        policy.textContent=s.error||(s.device_id===deviceId?t("Managed for this session","本次运行按应用控制"):t("Not managed","未接管"));
      }catch(e){policy.textContent=String(e);}
    };
    const selectDevice=async id=>{
      try{await call("select_app_hires_device",{deviceId:id});policy.textContent=t("Updating device policy…","正在切换设备策略…");setTimeout(refresh,850);}
      catch(e){policy.textContent=String(e);}
    };
    section.append(button(t("Use this mouse for app rules","按应用管理此鼠标"),()=>selectDevice(deviceId)),button(t("Stop and restore baseline","停止并恢复设备初始模式"),()=>selectDevice(null)),button(t("Refresh status","刷新状态"),refresh),policy);
    refresh();
  }
  return section;
}
function keyboardDeviceSetting(deviceId,control,title){
  const section=group(title),status=el("p",undefined,"hint"),controls=el("div");
  const req=target=>call("logitech_keyboard_setting",{deviceId,control,target});
  const label=v=>control==="fn"?(v?t("Media keys first","媒体功能优先"):t("F1–F12 first","F1–F12 优先")):String(v);
  const show=info=>{
    status.textContent=t("Device reports: ","设备回读：")+label(info.value);
    const [row,pick]=choice(title,info.values.map(v=>[v,label(v)]));pick.value=String(info.value);
    const apply=button(t("Apply to this keyboard","应用到此键盘"),async()=>{
      apply.disabled=true;try{show(await req(Number(pick.value)));}catch(e){status.textContent=String(e);}finally{apply.disabled=!info.writable;}
    });
    apply.disabled=pick.disabled=!info.writable;
    controls.replaceChildren(row,apply);
    if(!info.writable)controls.append(hint(t("Enable manual backlight on this keyboard first.","此键盘须已开启手动背光才能调亮度。")));
  };
  section.append(button(t("Read current state","读取当前设置"),async()=>{
    try{show(await req(null));}catch(e){status.textContent=String(e);}
  }),status,controls);return section;
}
function thumbSettings(deviceId){
  const f=group(t("Logitech thumb wheel","罗技拇指轮")),result=el("p",undefined,"hint"),body=el("div");
  const req=invert=>call("logitech_thumb",{deviceId,invert});
  const show=s=>{
    result.textContent=(s.inverted?t("Reversed","反向"):t("Normal direction","正常方向"))+" · "+(s.diverted?t("Vendor event routing","设备事件路由"):t("Standard horizontal wheel","标准横滚"))+" · "+s.resolution;
    const change=button(s.inverted?t("Restore default direction","恢复正常方向"):t("Reverse thumb wheel","反转拇指轮"),async()=>{
      change.disabled=true;try{show(await req(!s.inverted));}catch(e){result.textContent=String(e);}finally{change.disabled=false;}
    });body.replaceChildren(change);
    if(s.diverted){
      const summary=el("output");
      const standard=button(t("Restore standard horizontal scrolling","恢复标准横滚"),async()=>{
        standard.disabled=true;
        try{show(await call("logitech_thumb_standard",{deviceId}));}
        catch(e){summary.textContent=String(e);}
        finally{standard.disabled=false;}
      });
      const sample=button(t("Observe thumbwheel for two seconds","观察拇指轮两秒"),async()=>{
        sample.disabled=standard.disabled=change.disabled=true;
        summary.textContent=t("Move only the selected device’s thumbwheel now.","现在请只转动所选设备的拇指轮。");
        try{
          const r=await call("logitech_sample_thumb",{deviceId});
          summary.textContent=r.negative||r.positive
            ?t("Negative reports: ","负方向报告：")+r.negative+t(" · Positive: "," · 正方向：")+r.positive+t(" · Device displacement: "," · 设备位移：")+r.displacement
            :t("No matched motion report; not proof that the wheel is unsupported.","未收到匹配的运动报告，不能据此判定设备不支持。");
        }catch(e){summary.textContent=String(e);}finally{sample.disabled=standard.disabled=change.disabled=false;}
      });
      const end=button(t("Stop thumbwheel trial","停止试用"),()=>call("stop_thumb_trial").catch(e=>{summary.textContent=String(e);}));
      end.disabled=true;
      const start=button(t("Try thumbwheel rules for 20 seconds","试用拇指轮规则 20 秒"),async()=>{
        end.disabled=false;start.disabled=sample.disabled=standard.disabled=change.disabled=true;
        summary.textContent=t("Switch to the target app and turn the selected thumbwheel. Other HID++ queries wait until the trial ends.","请切到目标应用再转动所选拇指轮。试用结束前其他 HID++ 查询暂不可用。");
        try{
          const report=await call("start_thumb_trial",{deviceId});
          summary.textContent=report.reports===0?t("No matching thumbwheel motion received.","未收到匹配的拇指轮位移。"):
            t("Reports ","报告 ")+report.reports+t(" · rule steps "," · 规则步数 ")+report.planned_steps+
            t(" · accepted by queue "," · 已入队 ")+report.queued_steps+t(" · dispatch attempts "," · 尝试输出 ")+report.dispatch_attempts
            +t(" · dropped by input queue "," · 输入队列丢弃 ")+report.queue_drops+t(" · stale "," · 过期 ")+report.stale_reports;
        }
        catch(e){summary.textContent=String(e);}finally{end.disabled=true;start.disabled=sample.disabled=standard.disabled=change.disabled=false;}
      });
      body.append(sample,start,end,standard,summary);
    }
  };
  f.append(button(t("Read thumb wheel","读取拇指轮"),async()=>{try{show(await req(null));}catch(e){result.textContent=String(e);}}),result,body,
    hint(t("Direction changes preserve the existing event route.","只改方向，不改现有事件路由。")));
  return f;
}
function onboardProfiles(deviceId){
  const f=group(t("Onboard profiles","板载预设")),status=el("p",undefined,"hint"),body=el("div");
  const request=(target,mode=null)=>call("logitech_profile_slots",{deviceId,target,mode});
  const show=s=>{
    status.textContent=(s.onboard?t("Onboard mode","板载模式"):t("Host mode: switching unavailable","主机模式：不能切换板载预设"))+(s.factory_directory?t(" · Factory directory"," · 出厂目录"):"");
    const [label,slot]=choice(t("Select enabled slot","选择启用的预设"),s.profiles.map((p,i)=>[p.sector,t("Slot ","槽位 ")+(i+1)+(p.enabled?"":t(" · Disabled"," · 已禁用"))]));
    for(const [i,p] of s.profiles.entries())slot.options[i].disabled=!p.enabled;
    const first=s.profiles.find(p=>p.enabled);
    slot.value=String(s.active??first?.sector??"");
    const apply=button(t("Switch onboard profile","切换板载预设"),async()=>{
      if(slot.value==="")return;
      apply.disabled=true;
      try{show(await request(Number(slot.value)));}catch(e){status.textContent=String(e);}finally{apply.disabled=!s.onboard||!first;}
    });
    apply.disabled=slot.disabled=!s.onboard||!first;
    const [modeLabel, mode]=choice(t("Profile mode","预设工作模式"),[["on",t("Onboard","板载预设")],["host",t("Host","主机设置")]]);
    mode.value=s.onboard?"on":"host";
    const applyMode=button(t("Apply mode to this device","应用模式到此设备"),async()=>{
      applyMode.disabled=true;
      try{show(await request(null,mode.value==="on"));}catch(e){status.textContent=String(e);}
      finally{applyMode.disabled=false;}
    });
    body.replaceChildren(modeLabel,applyMode,label,apply);
  };
  f.append(button(t("Read profile slots","读取预设槽位"),async()=>{try{show(await request(null));}catch(e){status.textContent=String(e);}}),status,body,
    hint(t("Changing mode may change active button and DPI settings. Stored presets are not edited.","切换模式可能改变当前按键和 DPI 设置，不编辑设备中已有预设。")));
  return f;
}
function logitechRate(deviceId){
  const f=group(t("Hardware report rate","硬件回报率")),state=el("p",undefined,"hint"),body=el("div");
  const load=async target=>{
    try{
      const info=await call("logitech_report_rate",{deviceId,target});
      const hz=v=>(1e6/v).toFixed(1).replace(/\.0$/,"")+" Hz";
      state.textContent=t("Device setting: ","设备设定：")+hz(info.current_us);
      const [label,choiceRate]=choice(t("Target rate","目标回报率"),info.choices_us.map(v=>[v,hz(v)]));
      choiceRate.value=String(info.current_us);
      const apply=button(t("Apply to this device","应用到此设备"),async()=>{
        apply.disabled=true;try{if(choiceRate.value!=="")await load(Number(choiceRate.value));}finally{apply.disabled=!info.writable;}
      });
      apply.disabled=choiceRate.disabled=!info.writable;
      body.replaceChildren(label,apply);
      if(!info.writable)body.append(hint(t("Requires host mode; onboard mode is not changed automatically.","需要主机模式，不会自动关闭板载模式。")));
    }catch(e){state.textContent=String(e);}
  };
  f.append(button(t("Read polling settings","读取回报率设置"),()=>load(null)),state,body,
    hint(t("This is the device setting, not the measured report rate.","这是设备设定值，不是实测回报率。")));
  return f;
}
function logitechBattery(deviceId){
  const f=group(t("Battery","电池")),display=el("p",undefined,"hint");
  const charges={discharging:t("On battery","正在使用电池"),charging:t("Charging","正在充电"),
    full:t("Fully charged","充电完成"),error:t("Charging error","充电异常"),unknown:t("Charging state unknown","充电状态未知")};
  const levels={critical:t("Critical","电量极低"),low:t("Low","低电量"),good:t("Good","电量良好"),full:t("Full","电量充足")};
  const refresh=button(t("Read battery status","读取电池状态"),async()=>{
    refresh.disabled=true;
    try{
      const v=await call("logitech_battery",{deviceId});
      const amount=v.percent===null?(levels[v.level]??t("Percentage unavailable","设备未提供百分比")):v.percent+"%";
      display.textContent=amount+" · "+charges[v.charge];
    }catch(e){display.textContent=String(e);}finally{refresh.disabled=false;}
  });
  f.append(refresh,display);return f;
}
function logitechControls(deviceId){
  const f=group(t("Programmable controls","可编程控件")),summary=el("p",undefined,"hint"),body=el("div");
  const name=n=>n===0x53?t("Back","后退"):n===0x56?t("Forward","前进"):"0x"+n.toString(16).padStart(4,"0");
  const refresh=button(t("Read device controls","读取设备控件"),()=>load(null));
  async function load(change){
    refresh.disabled=true;
    try{
      const info=await call("logitech_controls",{deviceId,change});
      summary.textContent=t("Controls reported: ","设备报告控件数：")+info.controls.length;
      body.replaceChildren(...info.mappings.map(m=>{
        const section=el("div",undefined,"group"),label=t("Native mapping: ","原生映射：")+name(m.source)+" → "+name(m.current);
        if(!m.choices.length){section.append(hint(label+" · "+t("Read only","只读")));return section;}
        const [picker,field]=choice(name(m.source),m.choices.map(n=>[n,n===m.source?t("Default","默认动作"):name(n)]));
        field.value=String(m.current);
        const apply=button(t("Apply to this side button","应用到此侧键"),async()=>{
          apply.disabled=true;try{await load({source:m.source,target:Number(field.value)});}finally{apply.disabled=false;}
        });
        section.append(picker,apply,hint(label));return section;
      }));
      const details=el("details");details.append(el("summary",t("Device control IDs","查看设备控件编号")));
      for(const c of info.controls)details.append(hint(name(c.id)+" · "+t("task ","功能编号 ")+name(c.task)));
      body.append(details);
    }catch(e){summary.textContent=String(e);}finally{refresh.disabled=false;}
  }
  f.append(refresh,summary,body,hint(t("Only native Back / Forward can be reassigned. Other controls are read-only.","只调整侧键原生前进／后退功能，其他控件只读。")));
  return f;
}
function logitechPanel(){
  const f=group(t("Logitech device capability","罗技设备能力")),body=el("div");
  f.append(button(t("Scan supported direct interfaces","扫描有线／蓝牙直连接口"),async()=>{
    try{
      const result=await call("logitech_adapters"), rows=result.direct;
      const receiverNames={bolt:"Logi Bolt",unifying:t("Unifying","罗技优联"),unclassified:t("Unclassified Logitech receiver","未归类罗技接收器")};
      const receivers=result.receivers.map(r=>hint(receiverNames[r.kind]+" · 046d:"+r.product_id.toString(16)+" · "+t("detected only","仅识别，不连接配对")));
      if(!rows.length)receivers.push(hint(t("No supported direct Logitech HID++ interface found","未发现支持的直连 Logitech HID++ 接口")));
      if(result.other_interfaces)receivers.push(hint(t("Other reported Logitech interfaces: ","其他已报告的罗技接口：")+result.other_interfaces));
      body.replaceChildren(...receivers,...rows.map(d=>{
        const r=el("div"),status=el("div");
        const probe=button(t("Read capabilities","读取设备能力"),async()=>{
          probe.disabled=true;try{
            const features=await call("logitech_features",{deviceId:d.device_id});
            status.replaceChildren(...features.map(x=>el("p",x.name+" ("+x.code+"): "+(x.supported?t("Present · v","存在 · v")+x.version:t("Not available","不可用")))));
            if(features.some(x=>["0x1000","0x1004"].includes(x.code)&&x.supported))status.append(logitechBattery(d.device_id));
            if(features.some(x=>x.code==="0x1B04"&&x.supported))status.append(logitechControls(d.device_id));
            if(features.some(x=>x.code==="0x2201"&&x.supported))status.append(dpiControls(d.device_id));
            if(features.some(x=>x.code==="0x2202"&&x.supported))status.append(extendedDpi(d.device_id));
            if(features.some(x=>["0x2110","0x2111"].includes(x.code)&&x.supported))status.append(hardwareWheel(d.device_id,true));
            if(features.some(x=>x.code==="0x2121"&&x.supported))status.append(hardwareWheel(d.device_id,false));
            if(features.some(x=>x.code==="0x2150"&&x.supported))status.append(thumbSettings(d.device_id));
            if(features.some(x=>["0x8060","0x8061"].includes(x.code)&&x.supported))status.append(logitechRate(d.device_id));
            if(features.some(x=>x.code==="0x8100"&&x.supported))status.append(onboardProfiles(d.device_id));
            if(features.some(x=>["0x40A0","0x40A2"].includes(x.code)&&x.supported))status.append(keyboardDeviceSetting(d.device_id,"fn",t("Fn inversion","Fn 功能反转")));
            if(features.some(x=>x.code==="0x1981"&&x.supported))status.append(keyboardDeviceSetting(d.device_id,"backlight_timer",t("Backlight timing","背光定时")));
            if(features.some(x=>x.code==="0x1982"&&x.supported&&x.version>=3))status.append(keyboardDeviceSetting(d.device_id,"backlight_level",t("Backlight level","背光亮度")));
          }catch(e){status.textContent=String(e);}finally{probe.disabled=false;}
        });
        r.append(el("span",d.product+" · "+(d.transport==="bluetooth"?"Bluetooth":"USB")),probe,status);return r;
      }));
    }catch(e){body.textContent=String(e);}
  }),body,hint(t("Capability scan is read-only. DPI changes require an explicit Apply.","扫描只查询能力；DPI 仅在点应用后修改。蓝牙需先在系统中完成连接。暂不支持无线接收器。")));
  return f;
}
function pointerModifier(deviceId){
  const f=group(t("Modifier pointer speed","组合键指针速度")),status=el("p",undefined,"hint");
  const [mods,readMods]=modEditor(),factor=el("input");
  factor.type="number";factor.min=".5";factor.max="2";factor.step=".05";factor.value=".5";
  const label=el("label",t("Multiplier","倍率"),"row");label.append(factor);
  const show=s=>{
    status.textContent=s.issue||(s.device_id!==deviceId?(s.device_id?
      t("Another device is selected","当前选择了另一只鼠标"):t("Not active","未接管")):
      !s.watching?t("Restore needs verification","需要核对并恢复设备"):
      s.applied?t("Modifier speed active","组合键速度已生效"):t("Waiting for this combination","正在等待组合键"));
    stop.disabled=s.device_id!==deviceId;
  };
  const refresh=()=>call("pointer_mods_status").then(show).catch(e=>{status.textContent=String(e);});
  const apply=button(t("Use this modifier combination","启用此组合"),async()=>{
    if(!factor.checkValidity()||!readMods())return;
    apply.disabled=true;
    try{show(await call("pointer_mods",{deviceId,mods:readMods(),factor:Number(factor.value)}));}
    catch(e){status.textContent=String(e);}finally{apply.disabled=false;}
  });
  const stop=button(t("Stop and restore","停止并恢复"),async()=>{
    try{show(await call("pointer_mods",{deviceId,mods:null,factor:null}));}catch(e){status.textContent=String(e);}
  });
  stop.disabled=true;refresh();
  f.append(mods,label,apply,stop,button(t("Refresh status","刷新状态"),refresh),status,hint(t("Exact modifiers, only while the input engine is on. Restore manual pointer overrides first.","精确匹配组合，输入引擎开启时才生效。请先还原此鼠标的手动指针覆盖。")));
  return f;
}
function mouse(){
  const f=group(t("Mouse hardware","鼠标硬件")),list=el("div");
  const scan=async()=>{list.replaceChildren(hint(t("Scanning…","正在扫描…")));try{
    const devices=await call("list_devices");
    list.replaceChildren(...devices.map(dev=>{
      const vid=dev.vendor_id.toString(16).padStart(4,"0"),pid=dev.product_id.toString(16).padStart(4,"0");
      const row=el("div",dev.product+" · "+dev.usage+" · "+dev.transport+" · "+vid+":"+pid,"device");
      if(dev.usage==="Mouse"&&dev.device_id){
        const result=el("p",undefined,"hint");result.setAttribute("aria-live","polite");
        const measure=button(t("Measure report rate","测回报率"),async()=>{
          measure.disabled=true;result.textContent=t("Keep moving this mouse for 3 seconds…","连续移动这只鼠标 3 秒…");
          try{const r=await call("measure_mouse",{deviceId:dev.device_id});
            result.textContent=t("Observed motion: ","实测运动报告：")+r.hz.toFixed(1)+" Hz · "+r.reports+t(" reports"," 份报告")+
              t(" · interval "," · 间隔 ")+"P50 "+r.interval_p50_ms.toFixed(2)+" / P95 "+r.interval_p95_ms.toFixed(2)+" ms";
          }catch(e){result.textContent=String(e);}finally{measure.disabled=false;}
        });row.append(measure,result);
      }
      if(dev.usage==="Mouse"&&dev.device_id){
        const detail=el("div",undefined,"pointer-panel");
        const config=button(t("Pointer controls","指针设置"),async()=>{
          config.disabled=true;
          try{const caps=await call("pointer_status",{deviceId:dev.device_id});show(caps);}catch(e){detail.replaceChildren(hint(String(e)));}finally{config.disabled=false;}
        });
        const show=caps=>{
          detail.replaceChildren();
          const n=el("input");n.type="number";n.min=".5";n.max="2";n.step=".05";n.value="1";n.disabled=!caps.speed;
          const gain=el("label",t(" Speed × "," 速度倍率 "),"row");gain.append(n);
          const [lab,accel]=choice(t("Acceleration","加速度"),[["",t("Unchanged","保持当前")],["on",t("On","开启")],["off",t("Off","关闭")]]);accel.disabled=!caps.acceleration;
          const apply=button(t("Apply for this session","本次运行应用"),async()=>{
            if(!n.checkValidity())return;
            apply.disabled=true;try{show(await call("set_pointer",{deviceId:dev.device_id,factor:Number(n.value),noAcceleration:accel.value?accel.value==="off":null}));announce(t("Pointer settings read back from macOS","macOS 已回读设置"));}catch(e){announce(String(e));config.click();}finally{apply.disabled=false;}
          });apply.disabled=!caps.speed&&!caps.acceleration;
          const restore=button(t("Restore","还原"),async()=>{try{show(await call("reset_pointer",{deviceId:dev.device_id}));}catch(e){announce(String(e));}});restore.disabled=!caps.custom;
          detail.append(gain,lab,apply,restore,hint(caps.custom?t("Session override active","本次运行的指针覆盖已启用"):t("Only controls supported by this mouse are enabled","只能调节该鼠标可读写的参数")));
          if(caps.speed)detail.append(pointerModifier(dev.device_id));
        };
        row.append(config,detail);
      }
      return row;
    }));
    if(!devices.length)list.append(hint(t("No matching HID collections found","未找到匹配的标准 HID 设备")));
  }catch(e){list.replaceChildren(hint(String(e)));}};
  f.append(button(t("Scan connected devices","扫描已连接设备"),scan),list,
    hint(t("The Logitech panel shows controls verified by the selected device. Receiver support is not implemented.","罗技设备面板只显示所选设备回报的功能。暂不支持接收器。")));
  return [f,logitechPanel()];
}
const macKeys = {
 KeyA:0,KeyS:1,KeyD:2,KeyF:3,KeyH:4,KeyG:5,KeyZ:6,KeyX:7,KeyC:8,KeyV:9,KeyB:11,KeyQ:12,KeyW:13,
 KeyE:14,KeyR:15,KeyY:16,KeyT:17,Digit1:18,Digit2:19,Digit3:20,Digit4:21,Digit6:22,Digit5:23,Equal:24,
 Digit9:25,Digit7:26,Minus:27,Digit8:28,Digit0:29,BracketRight:30,KeyO:31,KeyU:32,BracketLeft:33,KeyI:34,
 KeyP:35,Enter:36,KeyL:37,KeyJ:38,Quote:39,KeyK:40,Semicolon:41,Backslash:42,Comma:43,Slash:44,KeyN:45,
 KeyM:46,Period:47,Tab:48,Space:49,Backquote:50,Backspace:51,Escape:53,F17:64,F18:79,F19:80,F20:90,
 NumpadDecimal:65,NumpadMultiply:67,NumpadAdd:69,NumLock:71,NumpadDivide:75,NumpadEnter:76,NumpadSubtract:78,
 NumpadEqual:81,Numpad0:82,Numpad1:83,Numpad2:84,Numpad3:85,Numpad4:86,Numpad5:87,Numpad6:88,Numpad7:89,Numpad8:91,Numpad9:92,
 F5:96,F6:97,F7:98,F3:99,F8:100,F9:101,F11:103,F13:105,F16:106,F14:107,F10:109,F12:111,F15:113,
 Home:115,PageUp:116,Delete:117,F4:118,End:119,F2:120,PageDown:121,F1:122,ArrowLeft:123,ArrowRight:124,ArrowDown:125,ArrowUp:126
};
const modChoices=[["Shift",131072],["Control",262144],["Option",524288],["Command",1048576]];
function modifierText(m){return modChoices.filter(([,v])=>(m&v)!==0).map(([a])=>a).join("+");}
function chordText(c){
  if(!c)return t("Record shortcut","录制快捷键");
  const n=Object.keys(macKeys).find(k=>macKeys[k]===c.key)??("#"+c.key);
  return [modifierText(c.mods),n.replace(/^Key|^Digit/,"")].filter(Boolean).join("+");
}
function capture(onChange,initial=null){
  const b=button(chordText(initial),()=>{b.dataset.wait="1";b.textContent=t("Press keys…","请按下快捷键…");});
  b.onkeydown=e=>{
    if(b.dataset.wait!=="1")return;
    e.preventDefault();e.stopPropagation();
    if(!Object.hasOwn(macKeys,e.code))return;
    const c={key:macKeys[e.code],mods:(e.shiftKey?131072:0)|(e.ctrlKey?262144:0)|(e.altKey?524288:0)|(e.metaKey?1048576:0)};
    b.dataset.wait="0";b.textContent=chordText(c);onChange(c);
  };return b;
}
function choice(label, options){
  const l=el("label",label,"row"),s=el("select");
  for(const [value,name] of options){const o=el("option",name);o.value=value;s.append(o);}
  l.append(s);return [l,s];
}
const triggers=[["click","Click","单击"],["hold","Hold and release","长按后释放"],["repeat","Repeat while held","按住连发"],["pan","Drag panning","拖动平移"],["left","Drag left","左拖"],["right","Drag right","右拖"],["up","Drag up","上拖"],["down","Drag down","下拖"],["wheel_up","Hold & wheel up","按住向上滚"],["wheel_down","Hold & wheel down","按住向下滚"],["wheel_left","Hold & wheel left","按住向左滚"],["wheel_right","Hold & wheel right","按住向右滚"]];
function modEditor(){
  const row=el("div",undefined,"group"),inputs=[];
  for(const [name,value] of modChoices){const l=el("label",undefined,"row"),x=el("input");x.type="checkbox";l.append(x,el("span",name));row.append(l);inputs.push([x,value]);}
  return [row,()=>inputs.reduce((n,[x,v])=>x.checked?n|v:n,0)];
}
const actionTypes=[
 ["key","Shortcut","快捷键"],["click","Modified click","修饰键点击"],
 ["app_switch","Next app","切到下一个应用"],["app_switch_previous","Previous app","切到上一个应用"],["mission_control","Mission Control","调度中心"],
 ["previous_space","Previous Space","上一个桌面"],["next_space","Next Space","下一个桌面"],
 ["show_desktop","Show Desktop","显示桌面"],["do_nothing","Do nothing","不执行动作"],["toggle_mic_mute","Toggle microphone mute","切换麦克风静音"],["toggle_ratchet","Toggle wheel ratchet","切换滚轮段落／自由转动"],["app_expose","App Exposé","当前应用窗口"],
 ["scroll_left","Scroll left","向左滚动"],["scroll_right","Scroll right","向右滚动"],
 ["zoom_in","Zoom in","页面放大"],["zoom_out","Zoom out","页面缩小"],["open_target","Open a configured target","打开已配置目标"]
];
function actionLabel(a){
  if(a.kind==="key")return chordText(a);
  if(a.kind==="click")return t("Click","点击")+" "+(a.button+1)+" "+modifierText(a.mods);
  if(a.kind==="pan")return t("Scroll by dragging","拖动滚屏");
  if(a.kind==="pan_zoom")return t("Zoom by dragging","拖动缩放");
  if(a.kind==="open_target")return t("Open slot ","打开目标 ")+(a.slot+1);
  const label=actionTypes.find(x=>x[0]===a.kind);
  return label?t(...label.slice(1)):a.kind;
}
function bindings(){
  const f=group(t("Mouse buttons","鼠标按键")),editor=group(t("Button gestures","按键手势"));
  f.append(check(t("Side buttons: back / forward","侧键：后退／前进"),"side_navigation"),
    slider(t("Long press threshold","长按阈值"),"hold_ms",100,1500,10," ms"),
    slider(t("Repeat interval","连发间隔"),"repeat_ms",35,600,5," ms"));
  (rules().mouse_bindings??[]).forEach((m,i)=>{
    const r=el("div",undefined,"binding"),a=m.action;
    r.append(el("span","#"+(m.button+1)+(m.with_button==null?"":" + #"+(m.with_button+1))+" "+t(...triggers.find(x=>x[0]===m.trigger).slice(1))+" "+modifierText(m.mods)+" → "+actionLabel(a)),
      button(t("Remove","移除"),()=>{patch("mouse_bindings",rules().mouse_bindings.filter((_,j)=>j!==i));render();}));editor.append(r);
  });
  const [bl,b]=choice(t("Button","按钮"),[[0,t("1 · Left","1 · 左键")],[1,t("2 · Right","2 · 右键")],...Array.from({length:6},(_,i)=>[i+2,String(i+3)])]);b.value="2";
  const [pl,partner]=choice(t("While this button is held","同时按住"),[["",t("None","无")],...Array.from({length:8},(_,i)=>[i,"#"+(i+1)])]);
  const [tl,tr]=choice(t("Trigger","触发"),triggers.map(([v,en,zh])=>[v,t(en,zh)]));
  const [mods,readMods]=modEditor();
  const [pzl,pza]=choice(t("Drag behavior","拖动功能"),[["pan",t("Scroll","滚动")],["pan_zoom",t("Page zoom","页面缩放")]]);
  const [al,ak]=choice(t("Action","动作"),actionTypes.map(([v,en,zh])=>[v,t(en,zh)]));
  const [cl,cb]=choice(t("Click button","点击按钮"),[[0,t("Left","左键")],[1,t("Right","右键")],[2,t("Middle","中键")]]);
  const [cm,readClickMods]=modEditor();let target=null;
  const [ol,os]=choice(t("Open target","打开目标"),(prefs.launchers??[]).flatMap((x,i)=>x?[[i,String(i+1)+" · "+x.value]]:[]));
  const shortcut=capture(c=>{target=c;});
  const p=el("label",undefined,"row"),pass=el("input");pass.type="checkbox";pass.checked=true;p.append(pass,el("span",t("Pass original button through","同时保留原按钮事件")));
  const multi=el("label",undefined,"row"),multiInput=el("input");multiInput.type="checkbox";multiInput.checked=true;
  multi.append(multiInput,el("span",t("Trigger for every wheel event","每格滚轮都触发")));
  const sync=()=>{
    multi.hidden=!tr.value.startsWith("wheel_");multiInput.disabled=["open_target","toggle_mic_mute","toggle_ratchet"].includes(ak.value);
    const pan=tr.value==="pan";pzl.hidden=!pan;al.hidden=p.hidden=pan;ol.hidden=pan||ak.value!=="open_target";
    shortcut.hidden=pan||ak.value!=="key";cl.hidden=cm.hidden=pan||ak.value!=="click";
    for(const opt of ak.options)opt.disabled=tr.value==="repeat"&&!["key","click"].includes(opt.value);
    if(ak.selectedOptions[0]?.disabled){ak.value="key";shortcut.hidden=false;}
  };
  ak.onchange=tr.onchange=sync;sync();
  editor.append(bl,pl,tl,mods,pzl,al,shortcut,cl,cm,ol,p,multi,button(t("Add gesture","添加手势"),()=>{
    const pan=tr.value==="pan",kind=pan?pza.value:ak.value,button=Number(b.value),mod=readMods(),passthrough=!pan&&pass.checked;
    if(kind==="key"&&!target){announce(t("Record a target shortcut","请先录制目标快捷键"));return;}
    const with_button=partner.value===""?null:Number(partner.value);
    if(with_button===button){announce(t("Choose a different held button","组合的两个按钮不能相同"));return;}
    if(button<2&&!mod&&!passthrough&&with_button===null){announce(t("Replacing an unmodified primary button is disabled. Add a modifier or pass the event through.","替换左键或右键须指定修饰键，否则请保留原事件。"));return;}
    if(kind==="open_target"&&os.value===""){announce(t("Configure an Open target in Settings first","请先在设置中配置一个打开目标"));return;}
    const action=kind==="key"?{kind,...target}:kind==="click"?{kind,button:Number(cb.value),mods:readClickMods()}:kind==="open_target"?{kind,slot:Number(os.value)}:{kind};
    const next={button,with_button,wheel_multishot:!["open_target","toggle_mic_mute","toggle_ratchet"].includes(kind)&&multiInput.checked,trigger:tr.value,mods:mod,action,passthrough};
    const list=(rules().mouse_bindings??[]).filter(m=>!(m.button===next.button&&(m.with_button??null)===with_button&&m.mods===next.mods&&m.trigger===next.trigger));
    if(list.some(m=>m.button===next.button&&(m.with_button??null)===with_button&&m.mods===next.mods&&(m.trigger==="pan"||pan))){
      announce(t("Drag panning is exclusive for the same button combination.","平移独占该按键组合。"));return;}
    patch("mouse_bindings",[...list,next]);render();
  }),hint(t("Desktop actions use macOS keyboard shortcuts. If those are disabled or remapped, the action may not fire.","同一按钮组合混用透传和拦截时，原事件要等释放后再决定是否补发。系统动作走 macOS 快捷键。")));
  return current?[f,editor]:[f,editor,clickthroughPolicy()];
}
function physicalKeyboard(){
  const f=group(t("Physical key substitution","物理键替换")),body=el("div");
  const options=[...Array.from("ABCDEFGHIJKLMNOPQRSTUVWXYZ",(ch,i)=>[4+i,ch]),[0x28,"Enter"],[0x29,"Esc"],[0x2a,"Backspace"],[0x2b,"Tab"],[0x2c,"Space"],[0x39,"Caps Lock"],...Array.from({length:12},(_,i)=>[0x3a+i,"F"+(i+1)]),[0x4f,"→"],[0x50,"←"],[0x51,"↓"],[0x52,"↑"],...["Left Ctrl","Left Shift","Left Option","Left Cmd","Right Ctrl","Right Shift","Right Option","Right Cmd"].map((n,i)=>[0xe0+i,n])];
  f.append(hint(t("Applies only to the selected keyboard. Existing mappings created by other apps are preserved.","只应用于选中的键盘，不覆盖其他程序设置的映射。")));
  const load=button(t("List keyboards","列出键盘"),async()=>{
    try{
      const devices=(await call("list_devices")).filter(d=>d.usage==="Keyboard"&&d.device_id);
      if(!devices.length){body.replaceChildren(hint(t("No keyboard service found","未发现可用键盘")));return;}
      const [label,device]=choice(t("Keyboard","键盘"),devices.map(d=>[d.device_id,d.product+" · "+d.transport]));
      const inputs=el("div"),report=el("p",undefined,"hint"),list=el("div");
      const [sl,source]=choice(t("Original","原键"),options),[dl,destination]=choice(t("Replacement","替换为"),options);
      const names=new Map(options);let rows=[];
      const renderRows=()=>list.replaceChildren(...rows.map((r,i)=>{
        const item=el("div",undefined,"binding");item.append(el("span",names.get(r.from)+" → "+names.get(r.to)),button(t("Remove","移除"),()=>{rows.splice(i,1);renderRows();}));return item;
      }));
      const states={active:t("macOS confirmed active","macOS 已确认生效"),available:t("No active mapping on this keyboard","此键盘当前无映射"),existing:t("Existing mapping not owned by this app","本键盘已有外部映射，未覆盖"),unavailable:t("HID event service unavailable","该键盘的 HID 事件服务不可用")};
      const show=state=>{report.textContent=states[state];apply.disabled=!["available","active"].includes(state);restore.disabled=state!=="active";};
      const refresh=async()=>{apply.disabled=restore.disabled=true;try{show(await call("physical_key_status",{deviceId:device.value}));}catch(e){report.textContent=String(e);}};
      const apply=button(t("Apply to keyboard","应用至该键盘"),async()=>{
        if(!rows.length){report.textContent=t("Add a substitution first","请先添加一条替换");return;}
        const id=device.value;device.disabled=apply.disabled=true;
        try{show(await call("apply_physical_keys",{deviceId:id,rows}));}
        catch(e){await refresh();report.textContent=String(e);}finally{device.disabled=false;}
      });
      const restore=button(t("Restore this app’s mapping","撤销本应用的映射"),async()=>{
        try{show(await call("reset_physical_keys",{deviceId:device.value}));}catch(e){report.textContent=String(e);}
      });
      inputs.append(sl,dl,button(t("Add substitution","添加替换"),()=>{
        const from=Number(source.value),to=Number(destination.value);
        if(from===to){report.textContent=t("Choose a different replacement","替换键不能与原键相同");return;}
        rows=rows.filter(r=>r.from!==from);rows.push({from,to});renderRows();
      }),list,apply,restore,report);
      device.onchange=()=>{rows=[];renderRows();refresh();};
      body.replaceChildren(label,inputs);refresh();
    }catch(e){body.replaceChildren(hint(String(e)));}
  });
  f.append(load,body);
  return f;
}
function keyboard(){
  const f=group(t("Keyboard mapping","键盘映射"));
  f.append(check(t("Quick preset: F18 to Escape","快捷预设：F18 映射为 Esc"),"f18_to_escape"));
  for(const [i,m] of (rules().key_bindings??[]).entries()){
    const r=el("div",undefined,"binding");
    r.append(el("span",chordText(m.source)+" → "+chordText(m.target)),button(t("Remove","移除"),()=>{
      patch("key_bindings",rules().key_bindings.filter((_,j)=>j!==i));render();
    }));f.append(r);
  }
  let source=null,target=null;
  const row=el("div",undefined,"group");
  row.append(capture(v=>{source=v;}),el("span","→"),capture(v=>{target=v;}),button(t("Add mapping","添加映射"),()=>{
    if(!source||!target){announce(t("Record both the input and output shortcuts","请录制输入和输出快捷键"));return;}
    const rest=(rules().key_bindings??[]).filter(m=>m.source.key!==source.key||m.source.mods!==source.mods);
    patch("key_bindings",[...rest,{source,target}]);render();
  }));
  f.append(row,hint(t("The physical HID layer and vendor keys are not changed.","这个快捷键映射不修改物理 HID 键位。")));return current?[f]:[f,physicalKeyboard(),logitechPanel()];
}
function clickthroughPolicy(){
  const f=group(t("Primary button click-through","左右键点击透传"));
  for(const [key,en,zh] of [["left_clickthrough","Left button","左键"],["right_clickthrough","Right button","右键"]]){
    const [row,pick]=choice(t(en,zh),[["inherit",current?t("Inherit global setting","跟随全局"):t("Default (allow)","默认允许")],
      ["allow",t("Allow per-action pass-through","允许按动作透传")],["block",t("Withhold mapped clicks","不透传已映射组合")]]);
    const val=rules()[key];pick.value=val==null?"inherit":val?"allow":"block";
    pick.onchange=()=>patch(key,pick.value==="inherit"?null:pick.value==="allow");f.append(row);
  }
  f.append(hint(t("This does not replace an unmodified primary click.","不会拦截未按修饰键的普通左右键。")));
  return f;
}
function exception(){
  const f=group(t("Exception apps","应用例外")),fields=el("div",undefined,"row"),input=el("input"),list=el("div",undefined,"group");
  input.type="text";input.setAttribute("aria-label",t("App Bundle ID","应用 Bundle ID"));input.placeholder="com.apple.finder";
  const add=()=>{const id=input.value.trim();if(!/^[a-zA-Z0-9._-]{1,180}$/.test(id)||!id.includes(".")){announce(t("Enter a valid bundle ID","请输入有效的应用 Bundle ID"));return;}
    if(!prefs.profiles[id])save({...prefs,profiles:{...prefs.profiles,[id]:{...prefs.global,inherit_scroll:true,inherit_buttons:true,inherit_keys:true,left_clickthrough:null,right_clickthrough:null,bypass_scroll:false,bypass_buttons:false,bypass_keys:false}}});
    current=id;activeTab=0;render();};
  fields.append(input,button(t("Add","添加"),add),button(t("Choose an installed app","选择已安装应用"),async()=>{
    try{const id=await call("choose_exception_app");if(id){input.value=id;add();}}
    catch(e){announce(String(e));}
  }));
  const running=el("div");
  f.append(button(t("List running apps","列出运行中的应用"),async()=>{try{
    const apps=await call("list_apps"),[row,pick]=choice(t("Choose an app","选择应用"),apps.map(([name,id])=>[id,name]));
    running.replaceChildren(row,button(t("Use selected app","添加所选应用"),()=>{input.value=pick.value;add();}));
  }catch(e){announce(String(e));}}),running);f.append(fields,hint(t("Focus a listed app to apply its own scroll, button and keyboard settings.","切到对应应用时，使用该应用的滚动、按键和键盘设置。")));
  for(const id of Object.keys(prefs.profiles)){
    const r=el("div",undefined,"row");
    r.append(button(id,()=>{current=id;activeTab=0;render();}),button(t("Remove","移除"),()=>{
      const profiles={...prefs.profiles};delete profiles[id];if(current===id)current="";save({...prefs,profiles});render();
    }));
    list.append(r);
  }
  f.append(list);
  if(!current)return [f];
  const bypass=group(t("Input exceptions","应用内透传") + " · "+current);
  bypass.append(check(t("Pass scroll through","停用滚轮变换"),"bypass_scroll"),
    check(t("Pass mouse gestures through","停用鼠标手势"),"bypass_buttons"),
    check(t("Pass key mappings through","停用键位映射"),"bypass_keys"));
  return [f,bypass,clickthroughPolicy()];
}
function select(label,key,values){
  const l=el("label",label,"row"),s=el("select");
  for(const [v,name] of values){const o=el("option",name);o.value=v;s.append(o);}s.value=prefs[key];s.onchange=()=>{save({...prefs,[key]:s.value});render();};l.append(s);return l;
}
function launchSettings(){
  const section=group(t("Open & Run targets","打开与运行目标"));
  const [sl,slot]=choice(t("Slot","目标编号"),Array.from({length:8},(_,i)=>[i,i+1]));
  const [kl,kind]=choice(t("Type","类型"),[["website",t("Website","网页")],["local_item",t("Local file or app","本地文件或应用")],["shortcut",t("Existing macOS Shortcut","已有的 macOS 快捷指令")]]);
  const value=el("input");value.type="text";value.setAttribute("aria-label",t("Target value","目标内容"));
  const choose=button(t("Choose a local item","选择本地项目"),async()=>{try{const path=await call("choose_launch_item");if(path)value.value=path;}catch(e){announce(String(e));}});
  const renderSlot=()=>{const old=prefs.launchers[Number(slot.value)];kind.value=old?.kind??"website";value.value=old?.value??"";choose.hidden=kind.value!=="local_item";};
  slot.onchange=renderSlot;kind.onchange=()=>{value.value="";choose.hidden=kind.value!=="local_item";};
  const edit=x=>{const next=[...prefs.launchers];next[Number(slot.value)]=x;save({...prefs,launchers:next});};
  section.append(sl,kl,value,choose,
    button(t("Save target","保存目标"),()=>{const v=value.value.trim();if(v)edit({kind:kind.value,value:v});}),
    button(t("Clear target","清除目标"),()=>{edit(null);renderSlot();}),
    hint(t("Assign this target under Buttons. Targets stay local and are removed from imported and exported profiles.","到「按键」中绑定目标。目标只保存在本机，不随 JSON 导入或导出。")));
  renderSlot();return section;
}
// 原生文件／确认窗口只允许一个，等待先前编辑保存后再打开。
async function withConfigDialog(command, complete){
  if(configDialogBusy)return false;
  configDialogBusy=true;
  for(const node of document.querySelectorAll("[data-config-dialog]"))node.disabled=true;
  try{
    await jobs;
    const result=await call(command);
    if(result)complete(result);
    return Boolean(result);
  }catch(e){
    announce(String(e));
    return false;
  }finally{
    configDialogBusy=false;
    for(const node of document.querySelectorAll("[data-config-dialog]"))node.disabled=false;
  }
}
function configButton(label, command, complete){
  const node=button(label,()=>withConfigDialog(command,complete));
  node.dataset.configDialog="true";
  node.disabled=configDialogBusy;
  return node;
}
/** 两处授权入口只在点击时打开系统设置。跳转失败时显示手动路径，允许重试。 */
async function openAccessibilitySettings(){
  try{
    await call("accessibility_settings");
    $("accessibility-error").hidden=true;
  }catch(e){
    console.error(e);
    $("accessibility-error").hidden=false;
  }
}
/** 让访达选中当前应用包。未打包时提示用户从应用包启动。 */
async function revealApplication(){
  try{
    await call("reveal_application");
  }catch(e){
    console.error(e);
    announce(t("Couldn’t locate the app. Launch Mouse Workbench.app and try again.","无法定位应用，请从 Mouse Workbench.app 启动后重试。"));
  }
}
/** 构建设置面板，授权与启停引擎由用户分别操作。 */
function settings(){
  const f=group(t("Preferences","偏好设置")),g=group(t("Input engine","输入引擎"));
  f.append(select(t("Appearance","外观"),"theme",[["system",t("System","跟随系统")],["light",t("Light","浅色")],["dark",t("Dark","深色")]]),select(t("Language","语言"),"locale",[["en","English"],["zh","简体中文"]]));
  g.append(hint(t("Input changes require Accessibility permission. The engine starts off each time the app is opened.","修改系统输入需要辅助功能权限。每次启动默认关闭引擎。")),
   button(t("Open Accessibility settings","打开辅助功能设置"),openAccessibilitySettings),
   button(t("Toggle engine","启用／停用引擎"),async()=>{try{await call("set_engine",{enabled:!status?.enabled});await poll();}catch(e){announce(String(e));}}));
  const dock=el("input");dock.type="checkbox";dock.checked=prefs.hide_dock_icon;
  dock.onchange=()=>save({...prefs,hide_dock_icon:dock.checked});
  const dockLabel=el("label",undefined,"row");
  dockLabel.append(dock,el("span",t("Hide Dock icon","隐藏 Dock 图标")));
  f.append(dockLabel,hint(t("When hidden, closing the window keeps the app in the menu bar.","隐藏后，关闭窗口仍可从菜单栏打开设置。")));
  const monitorHint=el("p",undefined,"hint");monitorHint.id="input-monitoring-status";g.append(monitorHint);
  const cap=el("input");cap.type="checkbox";cap.checked=prefs.show_caps_popup;
  cap.onchange=()=>save({...prefs,show_caps_popup:cap.checked});
  const capLabel=el("label",undefined,"row");
  capLabel.append(cap,el("span",t("Show Caps Lock changes","提示大写锁定变化")));
  g.append(capLabel);
  const files=group(t("Configuration files","配置文件")),io=el("div",undefined,"group");
  io.append(
    configButton(t("Import JSON","导入 JSON"),"import_preferences",loaded=>{
      prefs=saved=loaded;current="";render();announce(t("Configuration imported","已导入配置"));
    }),
    configButton(t("Export JSON","导出 JSON"),"export_preferences",()=>{
      announce(t("Configuration exported","已导出配置"));
    }),
    configButton(t("Restore defaults","恢复默认设置"),"reset_preferences",defaults=>{
      prefs=saved=defaults;current="";render();announce(t("Defaults restored","已恢复默认设置"));
    })
  );
  const login=group(t("Launch at login","登录时启动")),report=el("p",t("Checking macOS…","正在读取系统状态…"),"hint");
  let launchState="unavailable";
  const labels={disabled:t("Off","未启用"),enabled:t("Enabled","已启用"),requires_approval:t("Waiting for approval in macOS Login Items","需在系统设置「登录项」中批准"),not_found:t("No login item found for this bundle","系统未找到当前应用的登录项"),unavailable:t("Unavailable on this system or package","当前系统或应用包不可用")};
  const start=button(t("Register at login","登记登录启动"),async()=>changeLogin(true));
  const stop=button(t("Remove login item","移除登录项"),async()=>changeLogin(false));
  const updateLogin=s=>{launchState=s;report.textContent=labels[s];start.disabled=s==="unavailable"||s==="enabled";stop.disabled=s==="unavailable"||s==="disabled"||s==="not_found";};
  const changeLogin=async enabled=>{start.disabled=stop.disabled=true;try{updateLogin(await call("set_launch_at_login",{enabled}));}catch(e){updateLogin(launchState);announce(String(e));}};
  start.disabled=stop.disabled=true;
  call("login_status").then(updateLogin).catch(()=>updateLogin("unavailable"));
  login.append(report,start,stop,hint(t("This launches the app. Input control still requires Accessibility and explicit enablement.","只启动应用；输入引擎仍需辅助功能权限和手动启用。")));
  files.append(io);return [f,g,files,login,launchSettings()];
}
// 按当前配置重绘导航和面板，滚动位置重置到顶部。
function render(){
  document.documentElement.lang=prefs.locale==="zh"?"zh-CN":"en";
  document.documentElement.dataset.theme=prefs.theme;
  $("accessibility-error").textContent=t("Couldn’t open settings. Go to System Settings → Privacy & Security → Accessibility.","无法打开设置，请手动前往「系统设置 → 隐私与安全性 → 辅助功能」。");
  const openSettings=$("open-accessibility");
  openSettings.textContent=t("Open Settings","打开系统设置");
  openSettings.onclick=openAccessibilitySettings;
  const reveal=$("reveal-application");
  reveal.textContent=t("Show in Finder","定位应用");
  reveal.onclick=revealApplication;
  // 保存失败回滚后，已不存在的应用回退到全局。
  if(current&&!Object.hasOwn(prefs.profiles,current))current="";
  // 导航索引对应滚动、按键和键盘的继承字段，其余页面不显示配置切换栏。
  const policy={0:"inherit_scroll",2:"inherit_buttons",3:"inherit_keys"}[activeTab];
  const profileIds=policy?Object.keys(prefs.profiles):[];
  if(profileIds.length)profileIds.unshift(""); // 有例外时才加入全局选项。
  // 切换页面时保留配置选择。
  $("tabs").replaceChildren(...names.map((n,i)=>{
    const b=button("",()=>{activeTab=i;render();});b.append(svg(path[i]),el("span",t(...n)));if(i===activeTab)b.setAttribute("aria-current","page");return b;}));
  // 在当前页切换编辑目标，空列表同时清除上一页的按钮。
  $("profiles").replaceChildren(...profileIds.map(id=>{
    const b=button(id||t("Global","全局"),()=>{current=id;render();});
    b.setAttribute("aria-pressed",String(id===current));
    return b;
  }));
  const content=[scroll,mouse,bindings,keyboard,exception,settings][activeTab]();
  if(current&&policy){
    const header=group(t("App settings source","应用设置来源"));
    const row=check(t("Use current global settings","随全局设置更新"),policy);
    // 继承状态改变时同步更新本地控件的可编辑性，保留生效规则预览。
    row.addEventListener("change",()=>render());
    header.append(row,hint(t("Turning inheritance off restores this app’s saved local configuration.","关闭跟随时，恢复此应用原先保存的独立配置。")));
    if(rules()[policy]){
      for(const section of content)if(!section.dataset.effectivePreview)section.disabled=true;
      const message=hint(t("Local edits are inactive while inheriting. The preview shows effective rules.","跟随全局时，本地配置不生效；预览仍显示实际生效的规则。"));
      header.append(message);
    }
    content.unshift(header);
  }
  $("panel").replaceChildren(...content);
  $("panel").scrollTop=0;refreshGraph();updateStatus();
}
/** 按最近一次系统查询刷新底栏，未收到授权状态前保持引导隐藏。 */
function updateStatus(){
  if(!status)return;
  const text=status.running?t("Engine active","引擎运行中"):status.enabled?t("Engine starting","引擎启动中"):t("Engine off","引擎关闭");
  const summary=text+(status.temporary_config?t(" · Temporary configuration"," · 临时配置"):"")+(status.trusted?"":t(" · Accessibility required"," · 需要辅助功能权限"));
  // 状态未变时不重复触发读屏播报。输入监控权限独立于辅助功能。
  if($("status").textContent!==summary)$("status").textContent=summary;
  const actions=$("accessibility-actions");
  if(!actions.hidden&&status.trusted)$("accessibility-error").hidden=true;
  actions.hidden=status.trusted!==false;
  const monitor=$("input-monitoring-status");
  if(monitor)monitor.textContent=status.input_monitoring
    ?t("macOS confirms Input Monitoring access.","macOS 已确认输入监控权限。")
    :t("macOS does not report Input Monitoring access. If input or polling measurements fail, check Privacy & Security → Input Monitoring.","macOS 未报告输入监控权限。若输入或回报率测量不可用，请检查「隐私与安全性 → 输入监控」。");
  $("error").textContent=err||status.error||"";
}
// 前台恢复和定时查询共用递增序号，迟到的旧结果不能覆盖新状态。
let statusRequest=0;
// 仅最新查询完成后安排下一次轮询，手动刷新时取消等待。
let statusTimer;
/** 只读查询当前进程权限，失败时保留上次状态并显示错误。 */
async function poll(){
  clearTimeout(statusTimer);
  const request=++statusRequest;
  try{
    const next=await call("status");
    if(request!==statusRequest)return;
    status=next;
    updateStatus();
  }catch(e){
    if(request===statusRequest)announce(String(e));
  }finally{
    // 间隔 800 毫秒，避免慢查询导致定时请求堆积。
    if(request===statusRequest)statusTimer=setTimeout(poll,800);
  }
}
/** 配置加载后启动状态检查，从系统设置切回窗口时立即重查。 */
(async()=>{
  try{
    prefs=saved=await call("preferences");
    render();
    window.addEventListener("focus",poll);
    await poll();
  }catch(e){announce(String(e));}
})();
