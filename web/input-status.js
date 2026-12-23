"use strict";
window.renderMouseInput=()=>{
  const {mic,value,zh}=window.mouseInputState??{};
  document.documentElement.lang=zh?"zh-CN":"en";
  const labels=mic?(zh?["麦克风已取消静音","麦克风已静音"]:["Microphone unmuted","Microphone muted"]):
    (zh?["大写锁定已关闭","大写锁定已开启"]:["Caps Lock Off","Caps Lock On"]);
  document.getElementById("state").textContent=typeof value!=="boolean"?"":labels[Number(value)];
  const caps="M3 12 12 3l9 9h-5v5H8v-5zm5 8h8";
  const microphone="M9 5a3 3 0 0 1 6 0v6a3 3 0 0 1-6 0zm-3 6a6 6 0 1 0 12 0m-6 6v4m-4 0h8";
  document.getElementById("state-icon").setAttribute("d",mic?microphone+(value?"M3 3l18 18":""):caps);
};
window.renderMouseInput();
