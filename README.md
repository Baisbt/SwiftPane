# SwiftPane

Windows 11 x64 的单文件快捷设置面板。用 **Ctrl + Alt + Q** 控制音乐、亮度、蓝牙和 WLAN，用 **Ctrl + Alt + M** 直接调节各个应用的音量。

**[下载 SwiftPane.exe](https://github.com/Baisbt/SwiftPane/releases/latest/download/SwiftPane.exe)** · [更新记录与 SHA-256](https://github.com/Baisbt/SwiftPane/releases) · [显示器适配](#显示器适配) · [从源码构建](#从源码构建)

| 深色模式 | 浅色模式 |
| --- | --- |
| ![深色快捷设置](docs/dark.png) | ![浅色快捷设置](docs/light.png) |

截图由程序使用示例数据渲染。设备、应用和可用操作以本机为准。

## 安装与升级

- **首次使用**　把 `SwiftPane.exe` 放到固定目录并双击运行。托盘图标是两根滑杆，可能位于折叠菜单中。默认不接管系统入口，也不开机自启。
- **从 v0.1.0 升级**　右键托盘图标退出旧版，覆盖原位置的 EXE 后重新运行。个人设置位于 `%LOCALAPPDATA%\SwiftPane`，无需删除或重新配置。
- **校验下载**　在文件所在目录打开 PowerShell，运行 `Get-FileHash .\SwiftPane.exe -Algorithm SHA256`，与对应 Release 的校验值比对。
- **移除**　先关闭开机自启，再退出程序并删除 EXE。如需清除偏好，可另行删除配置目录。

## 快捷操作

| 操作 | 功能 |
| --- | --- |
| Ctrl + Alt + Q | 打开或收起快捷设置 |
| Ctrl + Alt + M 或托盘中键 | 打开或收起音量合成器 |
| Win + A / Win + Alt + V | 分别控制快捷设置和合成器，需在「快捷入口」中单独开启 |
| 点击媒体封面、歌名或歌手 | 切回播放器，或按媒体标题定位浏览器标签页 |
| 点击应用图标 / Shift + 滚轮 | 切换静音 / 微调应用音量 |
| Tab / Shift + Tab、方向键、Esc | 切换焦点、调节滑块、返回或关闭窗口 |

支持 `SwiftPane.exe --tray` 静默启动和 `SwiftPane.exe --mixer` 直达合成器。若快捷键被占用，可通过托盘打开面板。

## 独立设置窗口

点击齿轮打开设置。左侧可直接切换四个分类，修改即时保存。关闭设置窗口后，SwiftPane 继续在托盘运行。

![独立设置窗口，常规和主题选项](docs/light-settings.png)

- **常规**　选择跟随系统、浅色或深色，设置托盘左键行为和开机自启。移动 EXE 后，若旧路径已失效，可点击开关更新自启项。其他副本仍存在时会先要求确认。
- **快捷入口**　可选接管主任务栏的网络、音量、电池入口和系统快捷键。通过 Windows UI Automation 识别简体中文或英文任务栏按钮，识别失败时保留系统行为。启用接管时使用进程内输入钩子，不记录输入，退出后恢复系统行为。
- **音量**　直接选择系统默认、感知音量或对数音量，切换曲线不改变当前实际音量。
- **显示器适配**　查看接口、调节亮度、导入和编辑本地方案。

<details>
<summary>查看深色设置、快捷入口和音量曲线</summary>

![深色常规设置](docs/dark-settings.png)
![快捷入口开关](docs/light-shortcuts.png)
![三种音量曲线](docs/dark-curves.png)

</details>

## 音量合成器

| 应用音量 | 输出设备 |
| --- | --- |
| ![深色合成器](docs/dark-mixer.png) | ![输出设备列表](docs/dark-outputs.png) |

点击顶部设备名称切换默认播放设备。列表汇总多个输出上的音频会话，同一输出的同路径程序分组调节。系统声音只显示一行，优先控制默认设备。按住 Shift 在应用图标或滑块上滚动可微调音量，普通滚轮用于滚动列表。

主音量与应用音量共用所选曲线。感知音量采用平方曲线，对数音量通常每格 0.6 dB。设备无法提供分贝范围时，主音量回退到 Windows 百分比。

全屏游戏中可用快捷键唤出合成器。建议使用无边框全屏，独占全屏可能遮挡面板。切换输出使用非公开的 IPolicyConfig 接口，兼容性可能受 Windows 更新影响。[查看浅色合成器](docs/light-mixer.png)

## 媒体控制

支持 Windows 系统媒体控制的播放器可以提供播放状态、曲目和封面。切歌时监听媒体变更，并短暂补查延迟到达的封面。没有封面时，优先显示可识别的 B 站或抖音图标，再尝试应用图标和默认波形。

点击媒体卡片左侧可切回播放器。浏览器需向 Windows 暴露可匹配的标题和标签控件。多个标签同名或无法匹配时，只尝试切回浏览器。[B 站示例](docs/dark-bili.png) · [抖音示例](docs/light-douyin.png)

## 蓝牙与 WLAN

| 蓝牙设备 | 无线网络 |
| --- | --- |
| ![蓝牙连接和黑名单](docs/dark-bt.png) | ![WLAN 网络列表](docs/light-wifi.png) |

- 进入蓝牙页时扫描附近设备，离开后停止。可配对、移除设备，部分蓝牙音频设备支持连接或断开。电量显示取决于驱动。
- 点击「配对」旁的「拉黑」并确认，或在顶部「黑名单」中解除。运行时仅对收到的指定地址认证请求尝试拒绝。不会删除配对或阻止已配对设备重连。部分 BLE、随机地址设备可能不受支持，系统仍可能显示提示。
- WLAN 支持连接已保存网络、断开和刷新。Windows 可能要求位置权限。首次连接新网络可从设置左下角进入 Windows WLAN 设置。

## 显示器适配

点击齿轮 → **显示器适配**。上方显示当前屏幕的硬件 ID、接口和硬件读数。点击或拖动滑块即可调节亮度，滚轮每格调节 2%，聚焦后方向键每次调节 1%。滑块遵循适配方案的范围限制。下方可翻看已保存的方案，未匹配的型号也能编辑。

| 浅色 | 深色 |
| --- | --- |
| ![显示器适配浅色](docs/light-displays.png) | ![显示器适配深色](docs/dark-displays.png) |

1. 点击「当前模板」生成或打开本机型号的 INI。把模板和 [AI 适配指南](profiles/Guide.txt) 交给 AI，结合显示器型号与厂商文档调整参数。
2. 把文件保存到「方案目录」即 `%LOCALAPPDATA%\SwiftPane\Displays`，按硬件 ID 命名。可参考 [雷神 ZQ27F210L](profiles/TRG0000.ini)。每个用户独立保存，同型号共用一个方案。
3. 点击「重新检测」验证匹配和读数。检测不会写亮度。手动小幅调节并检查实际效果。重命名为 .bak 并重新检测即可恢复默认。INI 不支持脚本、DLL 路径或自定义寄存器。

### 接入厂商专用协议

若标准接口无法满足需求，可将 [驱动接口](src/display_driver.rs)、[内屏实现](src/brightness.rs) 和厂商 SDK 文档交给 AI，编写实现 `BrightnessDriver` 的 Rust 模块。将模块注册到 `display_driver::open` 中，按型号分派，并用实例路径和 HMONITOR 核对当前屏幕。无法唯一匹配时返回 None。读取返回 0–100 的百分比，写入接收已映射的百分比，避免重复映射。为设备调用设置超时并在 Drop 中释放句柄。审核之后重新编译，并在目标型号配置中使用 `backend=custom`。未编译相应驱动时此选项不可用。

## 资源占用

设备线程按需启动。收起快捷面板后停止定时刷新，短暂保留缓存，再释放闲置资源。设置窗口复用绘图资源，连续切换分类时复用动画缓冲区。实际内存占用随缩放、硬件、媒体封面和已启用的功能变化。

## 从源码构建

项目使用 Rust、Win32、Direct2D 和 DirectWrite。Windows x64 下安装稳定版 Rust MSVC 工具链、Visual Studio C++ 构建工具和 Windows SDK 后，在仓库根目录运行以下命令。

```powershell
cargo test --release --locked
cargo build --release --locked
```

输出文件为 `target\release\swiftpane.exe`。也可退出正在运行的项目副本后执行 `.\build.ps1 -Test`，生成 `dist\SwiftPane.exe`。图标和显示器适配指南随编译嵌入 EXE。

只生成示例截图时运行以下命令，BMP 输出到 `target`。其余忽略测试可能启动窗口、扫描蓝牙或临时改变亮度，运行前请检查对应测试。

```powershell
cargo test --release --locked -- --ignored checks::preview checks::settings_preview --test-threads=1
```
