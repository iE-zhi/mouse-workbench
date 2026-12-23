# 用户侧鼠标逻辑对照

同一个浏览器版本、同一屏幕与同一实体鼠标。各取三组：系统默认、BetterMouse、Mouse Workbench。每轮只开一个输入引擎；用同一刻度、方向和设置。不要同时授予或启用第二个输入引擎。

1. 在 Safari 打开本目录 index.html；点击开始，然后把鼠标移入框中。每轮执行一种操作，例如一格下滚、Shift+一格下滚、侧键点按、按住侧键平移。动作完毕后停止并分别保存。
2. 执行 `node trace.cjs 原版.json 工作台.json`，对照横轴、纵轴、修饰键、按钮序列和浏览器收事件的时长。回报量按浏览器 deltaMode 分组，不能混着比较。浏览器可能合并输入或转换单位；时长只是接收跨度，不是物理延迟。
3. 按住滚轮进行应用切换、真实设备回报、系统权限、唤醒、固件配置需另外观测。本页面不会访问其他窗口或硬件，不自动设置权限，不采集文本和位置，不联网。必须拿到两套真实样本才可判断对照结果。

`wheelSignature` 按单位和修饰键分别比较每轴累计绝对位移、方向反转次数及相邻事件间隔 P50/P95。净位移相同也可能在中间反向过；单个事件没有间隔，报告为 `null`。比较前只做一种操作，不让等待时间混入。统计的是浏览器收到的事件，不能当作滚轮硬件延时或自动判定 1:1。

### 原生 AppKit 接收端

`native-scroll.swift` 是独立诊断窗口，不编入正式应用。可用 `xcrun swiftc -parse-as-library -warnings-as-errors native-scroll.swift -o /tmp/mouse-native-scroll` 编译。开始采样后只记录窗口内滚轮事件，失焦、15 秒或 1000 条即停止；只有主动点导出才写 JSON。样本是 AppKit 原生接收值，包含精确滚动和惯性相位，不与浏览器的 deltaMode 直接混算，不提供硬件来源或未经验证的换算。按 [分来源工单](horizontal-ab.md) 分开标注样本。

用 `node native-trace.cjs 原版原生.json 工作台原生.json` 按精度、修饰键、输入相位和惯性相位对照，输出每轴净位移、累计绝对位移和双轴事件数。即使可见总位移一样，也会提示分组缺失或另一轴被截断。该脚本拒绝浏览器样本；不把同一组数据的相等自动判为设备 1:1。

`timeline` 额外按实际顺序列出连续相位组、相对首个事件的起点、组内跨度和数量，并标出首个相位顺序差异。P50/P95 是接收端相邻事件间隔，不是从拨动硬件到画面响应的延时。一条事件没有间隔；相位顺序无差异不代表时序相同。

原生窗口可在开始前切换「鼠标按钮」。此模式仅记录采样区内的按下、拖动、抬起、按钮号、点击次数和修饰键标志；不记录键盘或坐标。分别导出后运行 `node native-buttons.cjs 原版按钮.json 工作台按钮.json` 查看收到的事件顺序、缺少配对边沿和接收端按住时长。起止动作必须在同一采样区；离开采样区后缺少配对不能归因于被测程序。

从项目根目录运行 `./script/build_input_probe.sh` 可生成独立的 `dist/Pointer Input Probe.app`（Apple Silicon，Bundle ID `local.mouse-workbench.input-probe`）。它可作为两款应用使用相同应用例外及 A/B 测试的目标；构建不会启动它或改系统权限。已有同名采样包时脚本停止，不覆盖。

如需先核对工作台自身保存的规则，不必启动应用或申请权限：
```sh
"./dist/Mouse Workbench.app/Contents/MacOS/mouse-workbench" --wheel-preview profile.json local.mouse-workbench.input-probe 0 1 0
```
参数依次为显式配置、例外 Bundle ID（`-` 表示全局）、X、Y、十进制修饰键位掩码（`0` 表示无修饰键）。只接受四个单格方向。JSON 输出只描述路由规划，不发送事件，也不是实测时序。

批量对照可复制 `native-batch.example.json`，在同一目录放置原版与工作台的导出 JSON；未测填 `null`。执行 `node native-batch.cjs manifest.json` 一次列出缺样、空样、结构差异与结构相同的项目。它不会因结构相同就判定整体 1:1，也不能验证样本是否确由所填的原版产生。

### 固定一次验收用的构建

采样前在批次目录记录三个明确的签名包。此操作只读，不会启动应用，不会授予权限：
```sh
python3 test-fixtures/input/capture-provenance.py \
  --reference "$HOME/Downloads/BetterMouse.app" \
  --candidate "dist/Mouse Workbench.app" \
  --probe "dist/Pointer Input Probe.app" > capture-artifacts.json
```
只在没有同名记录的新批次创建该文件。实际采样要从记录中的路径启动，持续开发时在另一个位置构建，不要覆盖这三份验收包。批次结束后，同一命令加 `--check capture-artifacts.json`（去掉重定向），核对包标识、版本、主程序 SHA-256 和签名标识。原版不是 9171 或三份构建有任何变化，不能继续把这批数据归在一起。记录是构建核对，不自动证明进程实际取自该路径，不代表权限已打开，也不替代鼠标型号、连接方式和同设置对照。
