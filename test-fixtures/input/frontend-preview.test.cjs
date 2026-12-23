"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const {readFileSync} = require("node:fs");
const {join} = require("node:path");
const vm = require("node:vm");

test("inherited thumb preview uses current global threshold and keeps local draft",()=>{
  // 不启动原生应用；让启动读取保持待定，只运行纯前端的生效分类选择。
  const ctx = vm.createContext({window:{__TAURI__:{core:{invoke:()=>new Promise(()=>{})}}}});
  vm.runInContext(readFileSync(join(__dirname,"../../web/app.js"),"utf8"),ctx);
  const source = {global:{thumb:{threshold:240}},profiles:{
    "local.inherited":{inherit_scroll:true,thumb:{threshold:80}},
    "local.override":{inherit_scroll:false,thumb:{threshold:45}}
  }};
  const effective = id => ctx.effectiveScroll(source,id).thumb.threshold;
  assert.equal(effective("local.inherited"),240);
  assert.equal(effective("local.override"),45);
  assert.equal(effective("local.unspecified"),240);
  source.global.thumb.threshold=300;
  assert.equal(effective("local.inherited"),300);
  assert.equal(source.profiles["local.inherited"].thumb.threshold,80);
});

test("configuration dialogs reject overlap and recover after cancel",async()=>{
  const field={disabled:false};
  let resolve;
  const calls=[];
  const ctx=vm.createContext({
    document:{querySelectorAll:()=>[field]},
    window:{__TAURI__:{core:{invoke:name=>{
      if(name==="preferences")return new Promise(()=>{});
      calls.push(name);
      return new Promise(done=>{resolve=done;});
    }}}}
  });
  vm.runInContext(readFileSync(join(__dirname,"../../web/app.js"),"utf8"),ctx);
  const first=ctx.withConfigDialog("import_preferences",()=>assert.fail("cancel should not apply"));
  assert.equal(field.disabled,true);
  assert.equal(await ctx.withConfigDialog("reset_preferences",()=>assert.fail("must not start")),false);
  assert.deepEqual(calls,["import_preferences"]);
  resolve(null);
  assert.equal(await first,false);
  assert.equal(field.disabled,false);
  const next=ctx.withConfigDialog("export_preferences",result=>assert.equal(result,true));
  await Promise.resolve();
  resolve(true);
  assert.equal(await next,true);
  assert.deepEqual(calls,["import_preferences","export_preferences"]);
});

// 模拟系统授权、撤销和跳转失败，确认只在点击时打开设置，并保留引擎错误。
test("footer follows Accessibility changes and retries settings without starting the engine",async()=>{
  // 只模拟底栏，初始权限未知，不挂载设置页。
  const actions={hidden:true},failure={hidden:true};
  const fields={status:{},error:{},"accessibility-actions":actions,"accessibility-error":failure};
  const calls=[],errors=[];
  let trusted=false,failOpen=true;
  // 延迟一次未授权结果，模拟切回窗口时前一次轮询仍未完成。
  let delayedStatus;
  // 暂停启动流程，轮询和跳转结果由测试控制，禁止实际访问 macOS。
  async function invoke(name){
    if(name==="preferences")return new Promise(()=>{});
    if(name==="status")return delayedStatus??{trusted,input_monitoring:!trusted,error:"engine error"};
    calls.push(name);
    if(failOpen)throw new Error("open failed");
  }
  const ctx=vm.createContext({
    window:{__TAURI__:{core:{invoke}}},
    // 只手动推进轮询，不启动真实计时器。
    clearTimeout:()=>undefined,setTimeout:()=>1,
    // 允许按 ID 查找底栏元素并收集跳转错误。
    document:{getElementById:id=>fields[id]},
    console:{error:e=>errors.push(e.message)}
  });
  vm.runInContext(readFileSync(join(__dirname,"../../web/app.js"),"utf8"),ctx);
  await ctx.poll();
  assert.equal(actions.hidden,false);
  assert.deepEqual(calls,[]);
  await ctx.openAccessibilitySettings();
  assert.equal(failure.hidden,false);
  assert.deepEqual(errors,["open failed"]);
  assert.equal(fields.error.textContent,"engine error");
  failOpen=false;
  await ctx.openAccessibilitySettings();
  assert.equal(failure.hidden,true);
  await ctx.revealApplication();
  assert.equal(actions.hidden,false);
  // 已授权后迟到的旧结果不得恢复提示，实际撤销后应再次显示。
  const stale=Promise.withResolvers();
  delayedStatus=stale.promise;
  const pending=ctx.poll();
  delayedStatus=null;
  trusted=true;
  await ctx.poll();
  stale.resolve({trusted:false});
  await pending;
  assert.equal(actions.hidden,true);
  trusted=false;
  await ctx.poll();
  assert.equal(actions.hidden,false);
  assert.deepEqual(calls,["accessibility_settings","accessibility_settings","reveal_application"]);
});
