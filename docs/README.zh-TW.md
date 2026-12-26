<div align="center">

# dgxtop

**Linux 與 DGX Spark 上的 NVIDIA GPU 終端監控工具**

所有 GPU、每個工作佔用多少記憶體與整台機器，一個畫面看完；<br>
每個 GPU 工作從開始到結束都有紀錄，包括它怎麼結束。

[English](../README.md) · [日本語](README.ja.md) · [專案頁面](https://dennysora.me/zh-hant/projects/tools/dgxtop/) · [運作原理](https://dennysora.me/zh-hant/projects/tools/dgxtop/#architecture)

[![Release](https://img.shields.io/github/v/release/DennySORA/dgxtop)](https://github.com/DennySORA/dgxtop/releases/latest)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](../LICENSE)
[![Rust](https://img.shields.io/badge/rust-1.100.0-orange.svg)](../rust-toolchain.toml)
[![CI](https://github.com/DennySORA/dgxtop/actions/workflows/ci.yml/badge.svg)](https://github.com/DennySORA/dgxtop/actions/workflows/ci.yml)

<img src="images/screenshots/dgx-spark-overview.png" alt="DGX Spark 上的 dgxtop 總覽：CPU、分成系統與兩個上色 GPU 程序的統一記憶體、GB10 GPU、磁碟與網路表格，以及 GPU 程序表" width="100%">

<sub>DGX Spark 上的總覽。GB10 與 CPU 共用記憶體，所以 RAM 長條會分出系統佔用的部分，以及每個 GPU 程序各自上色的部分。</sub>

</div>

## 安裝

```bash
curl -fsSL https://raw.githubusercontent.com/DennySORA/dgxtop/main/install.sh | bash
```

支援 x86_64 或 aarch64 的 Linux，glibc 2.34 以上（Ubuntu 22.04、Debian 12、RHEL 9 及更新版本），包括 DGX Spark。WSL 2 可以執行 Linux 版。GPU 指標需要 NVIDIA 驅動；沒有驅動時，CPU、記憶體、磁碟與網路照常顯示。不支援 WSL 1、musl、macOS 與 Windows。

安裝程式會依 CPU 選擇對應的版本，以 release 的 `SHA256SUMS` 驗證後安裝到 `~/.local/bin`。舊版本會保留，執行 `./install.sh --rollback` 就能還原。要安裝特定版本，在 `bash` 後面加上 `-s -- --version v2.7.0`。

也可以用 Rust 1.100.0 從原始碼建置（由 `rust-toolchain.toml` 固定）：

```bash
git clone https://github.com/DennySORA/dgxtop.git
cd dgxtop
cargo build --release --locked
./target/release/dgxtop
```

## 功能

htop 以 CPU 為主，nvtop 和 nvidia-smi 只在你盯著的時候顯示 GPU。dgxtop 以 GPU 為主，顯示每個工作佔用多少 GPU 記憶體，並記錄每個 GPU 工作與整台機器。

- **一眼看完所有 GPU。** 每張 GPU 的使用率、記憶體、溫度、功耗、時脈與風扇，附即時圖表。量表、圖表的每一欄與溫度都以 100 階漸層上色：0% 綠、50% 橘、100% 紅（溫度以 0–100°C 計）。
- **依程序區分記憶體。** 佔用 GPU 記憶體最多的八個程序各有一種顏色，記憶體長條、圖表與程序表都用同一種顏色，一眼看出哪個工作佔用多少；佔用再少，在記憶體長條上也至少保有一格自己的顏色。在 DGX Spark 上，長條下方的圖表中不到一列高的柱子會畫成一列高，依比例分給各工作與系統，兩種顏色都看得到。顏色由程序名稱決定，所以工作或 dgxtop 重開後顏色不變，除非另一個列出的程序已經佔用那個顏色。
- **用實際執行的程式命名。** `python -m vllm.entrypoints.openai.api_server` 顯示為 `vllm.api_server`，在 `ComfyUI` 資料夾執行的 `python main.py` 顯示為 `ComfyUI/main`，而不是 `python3`。
- **GPU 程序。** 所有使用 GPU 的程序，以及所在的 GPU、類型（運算或圖形）、GPU 使用率、GPU 記憶體、CPU 與 RAM。可依任一欄排序、依 GPU 或名稱篩選，用 `K`（SIGTERM）或 `F9`（SIGKILL）結束程序：dgxtop 會先詢問，按 `y` 立即送出訊號，程序一結束就會從列表消失。
- **程序歷史（Process History）。** 每個 GPU 程序從開始到結束都記錄成一次執行：執行時間、GPU 記憶體與 RAM 峰值、GPU 與 CPU 使用率，以及結束方式：以結束碼結束、被訊號終止、從 dgxtop 結束、很可能是 OOM killer、因 GPU 發生錯誤而結束，或仍在執行。打開一次執行，可以看到完整命令列、工作目錄，以及 CPU、記憶體、GPU、執行緒、開啟的檔案、磁碟與網路的圖表，還有它用的 GPU 耗了多少電、溫度多高。不再需要的執行可以刪除，可逐筆勾選或一次全選。
- **總覽歷史（Overview History）與 GPU 歷史（GPU History）。** 兩個分頁，都以 1 秒到 24 小時、對齊本地時間的長條呈現；每張圖都有目前值、平均與最大值，功耗圖附耗電量。每一秒都有紀錄，所以昨晚的訓練可以一秒一秒回頭看：往回翻，或點圖表看得更細。總覽歷史是整台機器：CPU、記憶體與記憶體壓力、機器回報的每個溫度（CPU、SoC、每張 GPU、磁碟）、功耗、磁碟與網路。GPU 歷史是單一 GPU：使用率與記憶體活動、記憶體、溫度與風扇、功耗；有多張 GPU 時選擇要看的那一張，或選 `GPU Overview` 把所有 GPU 放在一起比較。讀得到 CPU 功耗時，機器的功耗圖是 CPU 加所有 GPU 的總功耗與 CPU 功耗，各附耗電量。
- **完整的 GPU 細節。** 一次看一張 GPU：
  - 效能狀態、降頻原因與每種原因壓低了多久、時脈，以及 dgxtop 啟動後驅動回報過的錯誤；
  - 各個引擎；在驅動有計數的 GPU 上（RTX 5080 有；RTX 3060 與 GB10 沒有）還有著色器在做什麼：圖形、SM、佔用率、張量、FP64、FP32、FP16、整數與記憶體頻寬，各自佔晶片能力的比例；
  - 記憶體與記憶體匯流排、PCIe 連線、流量、恢復次數與錯誤、NVLink-C2C；
  - 溫度上限、風扇的百分比與每分鐘轉速、功耗上限與耗電量；
  - CUDA、驅動、NVML 與 Linux 核心版本；
  - 裝置、PCI 與韌體、NUMA 與 CPU 親和性、P2P 路徑。

  GPU 不回報的值不會佔一行。
- **整台機器。** 每顆核心的 CPU 使用率、CPU 溫度與功耗，以及每種核心目前與最高的頻率（被 cpufreq 限制時一併顯示上限）；記憶體、swap 與其換入／換出速率、緩衝區與快取；磁碟的可用空間、IOPS、延遲與硬碟溫度；網路流量、錯誤與丟包。程序會列出擁有者的登入名稱（只讀本機的 `/etc/passwd`）；有程序在編碼或解碼影片時，還會列出每個程序佔用 GPU 編碼器與解碼器的比例。讀得到 CPU 功耗時（powercap，或 GB10 的功耗感測器），頂端標題列會顯示 CPU 與所有 GPU 的總功耗；這不是插座端的整機功耗，任一部分讀不到時就不顯示。
- **機器本身在做什麼。** 主機的其餘部分有自己的畫面：誰佔用 RAM（核心、驅動、程式、共享記憶體、快取），現在與最近幾分鐘；每個有感測器的零件的溫度，連記憶體模組、晶片組與 Wi-Fi 卡都有；每個風扇，依實際轉速轉動；中斷、上下文切換，以及 CPU 因過熱被壓低了多久；每顆硬碟的型號、連線、忙碌程度與每個請求的時間；網路連線速度、TCP 連線數與重傳；以及這台機器是什麼，有更新在等重新開機時也會說。
- **記憶體壓力，而不是虛構的 VRAM 數字。** 顯示核心回報的記憶體、CPU 與 I/O 壓力（PSI）在 10 秒、1 分鐘、5 分鐘內的數值：工作因為等待該資源而停頓的時間比例；另外顯示開機以來核心因記憶體不足而終止的程序數。壓力能回答「剛才變慢是不是記憶體造成的」，不能回答「還剩多少空間」；剩多少要看 Memory 面板的 `avail`。RAM 用了七成的機器，壓力仍可能是 0 %。總覽只在壓力有任一平均值大於零時才列出它；`avail` 旁會寫出它佔 RAM 的比例，顏色代表剩得有多少。
- **平時安靜，有事才說。** 需要你處理的事只用最後一行右側的一行字說，一次一件、最嚴重的先說；畫面不會因此移動，也不會被蓋住：
  - GPU 因為過熱、供電或自我保護而降速，附上目前時脈與 boost 最高時脈，以及該檢查什麼（`GPU 0 is slowed by heat: 91 °C, 1500 of 3090 MHz · check its cooling`）；
  - 驅動回報 GPU 本身發生錯誤（`Xid`），用白話寫出是什麼錯誤與怎麼處理；
  - 工作跑了半小時以上，接著停下來的時間遠超過以往，卻還佔著 GPU 記憶體：可能卡住了；
  - 照目前的速度，RAM、GPU 記憶體或某個檔案系統幾小時內就會滿；
  - 執行五分鐘以上的工作失敗或當掉，附上原因與時間。

  事情過去或按 `Esc` 之後就會消失，按 `f` 會打開它所說的那次執行。順利結束的長時間工作只顯示八秒。功耗上限與電壓上限是 GPU 滿載時的正常狀態：GPU 畫面會列出來，但不會發通知。
- **為 DGX Spark 打造。** 在 GB10 的統一記憶體上，RAM 長條會分出系統佔用與每個 GPU 工作佔用的部分；GPU 畫面顯示還可用的記憶體與記憶體壓力，而不是一個 GPU 實際上沒有的 VRAM 容量。dgxtop 也會讀取 GB10 的 CPU 叢集溫度（並標出最熱的叢集）、兩個風扇、NVLink-C2C 連線與所執行的 DGX 版本，並提供原生 aarch64 版本。
- **程式內設定。** 一頁列出所有設定、可選的值與效果：主題、動畫、讀取間隔、顯示哪些面板、`K` / `F9` 能不能結束程序。用方向鍵選，或直接點選；變更立即生效，並保存到下次啟動。下方是每個資料來源的狀態。

## 畫面

### 總覽

每張 GPU 的使用率與記憶體、標出型號的 CPU（Arm 則列出各類核心，DGX Spark 上是 `10× Cortex-A725 + 10× Cortex-X925`）、記憶體、最忙的磁碟與網路介面，以及上色的 GPU 程序。按 `c` 會把 CPU 展開成感測器與每顆核心各一格：長條、使用率，以及機器有提供時它自己的溫度與時脈。`i` / `n` 可以把磁碟 I/O 與網路面板折疊成一行，讓程序表拿到其餘空間；`o` 全部展開（點一下折疊的那一行也可以）。每個可折疊的面板會在標題上標出它的鍵，折疊狀態重啟後仍會保留。不論有多少程序，磁碟與網路面板都會保留自己的圖表；`z` 會暫時讓 GPU 程序表佔滿整個總覽，方便瀏覽與操作；再按一次 `z`、按 `Esc` 或切到別的畫面就恢復。圖表不會從空白開始：重新啟動後會接著先前記錄的每一秒畫下去。

<img src="images/screenshots/workstation-overview.png" alt="雙 GPU 工作站上的 dgxtop 總覽：使用率 97% 的 RTX 5080 與 RTX 3060、磁碟與網路表格，以及四個各有顏色的 GPU 程序" width="100%">

### 即時畫面

按 `0` 會用即時畫面蓋滿整個螢幕，站在房間另一頭也看得清楚：每張 GPU 的使用率以最高 15 列的大字顯示，附上記憶體、溫度、功耗、時脈、佔用最多記憶體的程序，以及最近幾分鐘的天際線圖。數字會流暢地變成下一個數字，背後的極光隨負載變亮。按 `0`、`Esc` 或任一畫面的鍵就回去。

### GPU

一次看一張 GPU：固定在上方的四條即時長條，接著是驅動回報的所有資訊。像 GB10 這種不回報功耗上限的 GPU，功耗長條以存在磁碟的歷史紀錄中最近 30 天的最高功耗為滿格；在紀錄涵蓋到今天以前之前，只顯示功耗數值。用 `←` / `→`（`h` / `l`）切換 GPU；放不下的區塊會排到後面的頁面，頁面上方的分隔線標出目前頁數與按鍵，用 `↑` / `↓` 換頁。

<img src="images/screenshots/dgx-spark-gpu.png" alt="DGX Spark 的 GB10 GPU 頁面：狀態、時脈、統一記憶體、PCIe、NVLink-C2C、溫度門檻、功耗與耗電量、CUDA 13.0、驅動與 Linux 核心、裝置、PCI 與韌體、拓樸" width="100%">

<img src="images/screenshots/workstation-gpu.png" alt="滿載 RTX 5080 的 GPU 頁面：受功耗上限限制的狀態、時脈、VRAM 與 BAR1、PCIe Gen5、風扇與溫度門檻、功耗上限、CUDA 13.4、驅動、裝置、韌體，以及到第二張 GPU 的路徑" width="100%">

<sub>上：GB10，統一記憶體與 NVLink-C2C；下：RTX 5080，VRAM 與 PCIe Gen5。序號與 UUID 已遮蔽。</sub>

### 總覽歷史與 GPU 歷史

歷史圖表分成兩個分頁，都以 1 秒到 24 小時的長條呈現（`←` / `→`，或 `w` / `W`），每一格有兩條，每張圖都有目前值、平均與最大值。一條長條就是那段時間的平均，兩次讀值之間不會捏造任何數字。

`[` 往回翻半個畫面，`]` 往後翻；滾輪左右滾動也可以，標題會寫出正在看的時間。點一下圖表會放大該處的時間，切換長條大小時中間的時間不變，`Esc` 回到現在。程序歷史中打開的執行，圖表也是同樣的操作。

**總覽歷史**（`3`）是整台機器，不論看哪張 GPU 都一樣：CPU、記憶體、機器回報的每個溫度（每個 CPU 封裝、SoC、每張 GPU 與磁碟）、功耗（讀得到時是總功耗與 CPU 功耗，否則是每張 GPU 的功耗）、磁碟與網路。

**GPU 歷史**（`4`）是單一 GPU：使用率（下方是記憶體被讀寫的時間比例）、記憶體、溫度（下方是風扇轉速）與功耗。從未轉動的風扇、一直是零的記憶體活動不會畫成空圖。有多張 GPU 時，一打開先是 `GPU Overview`，把每張 GPU 的使用率、記憶體、溫度與功耗放在一起比較，各用自己的顏色；用 `↑` / `↓` 或點名稱就換成單一 GPU，頁面上每張圖都是那張 GPU 的。這裡選的 GPU 與 GPU 頁面顯示的是同一張。

分頁的圖表放不下時，長條大小列下方的分隔線會標出上方與下方還有幾個面板，用 `PgUp` / `PgDn` 捲動，總覽歷史也可以用 `↑` / `↓`。想讓關注的圖表大一點，可以用各面板標題上標出的鍵把其他面板折疊成標題列（集中在最上面）：總覽歷史是 `c` CPU、`m` 記憶體、`t` 溫度、`p` 功耗、`i` 磁碟、`n` 網路；GPU 歷史是 `u` 使用率、`v` 記憶體、`t` 溫度、`p` 功耗。`o` 展開該分頁的所有面板；折疊狀態重啟後仍會保留。`s` 會收起記憶體面板的兩條壓力圖（`some` 與 `full`），只留下已用 RAM；再按一次 `s` 或按 `o` 就會回來。

<img src="images/screenshots/workstation-overview-history.png" alt="雙 GPU 工作站以 1 分鐘長條呈現的總覽歷史：CPU、記憶體、GPU 使用率、GPU 記憶體、GPU 溫度、GPU 功耗與耗電量、磁碟與網路，以及每張 GPU 的平均與峰值表" width="100%">

### 系統

機器本身。上方是誰佔用 RAM（一條長條與最近幾分鐘的圖），以及每個零件各一條溫度長條；下方分區塊列出風扇、核心的工作、記憶體細節、主機板電壓、網路、硬碟，以及這台機器是什麼。機器沒有提供的資訊不會佔一行。

按 `h` / `l` 可以看這台機器出過什麼問題：最前面是 `Serious`（嚴重），接著依類別分成 `Power & crashes`（斷電與當機）、`Hardware`（硬體）、`GPU` 與 `Programs`（程式）。dgxtop 從系統日誌找出突然停機、核心當機、CPU／記憶體／硬碟／檔案系統／PCIe 錯誤、GPU 錯誤、記憶體不足、程式崩潰與服務失敗，啟動之前發生的也算。嚴重的永久保存，其餘保存 7 到 365 天，每一種都會標示。

**停機前的最後幾分鐘。** 執行期間，dgxtop 每 10 秒把數值寫進硬碟，CPU 或 GPU 高負載時每 2 秒一次：功耗與它的尖峰和跳動、負載、溫度、電壓、時脈、功耗上限、記憶體、風扇，以及最忙的程式。突然停機後，事件裡會有停機前五分鐘的紀錄，並列出每條線索與它們指向的零件（電源供應器、市電、主機板、CPU、記憶體、GPU、硬碟、散熱或軟體）。這些是線索，不是證明：短於約 20 毫秒的跳動，或兩次讀取之間的電壓下陷看不到。硬碟的異常斷電次數需要 root，以及 `nvme-cli` 或 `smartmontools`。

`Enter` 打開事件，`y` 把整個事件複製成附有說明的 JSON，可以直接貼給別人或語言模型；`dgxtop --events-json` 會以同樣方式印出所有事件。

### 程序歷史

每個 GPU 程序都是一次執行，仍在執行的永遠在最上面，其後是最新的：何時開始、執行多久、GPU 記憶體與 RAM 峰值，以及結束方式。按 `Enter` 打開一次執行：上方固定顯示它的資訊（開始與結束時間、執行多久、父程序、工作目錄、程式、cgroup 與命令列；`e` 顯示完整命令列、`y` 複製），下方是圖表。GPU 面板的標題會列出每張 GPU 的型號（例如 `GPU 0 · RTX 5080`），並分開顯示這次執行用到的每張 GPU：它在該 GPU 的使用率（`util 0`；像 GB10 這種驅動不提供每程序使用率的，改顯示該 GPU 整體的使用率 `dev 0`）與它在該 GPU 的記憶體（`mem 0`）；超過四張時，其餘的併入加總（`util Σ`、`mem Σ`）。`dev` 是同一時間該 GPU 上所有程序的合計，兩個工作共用一張 GPU 時，兩次執行都會顯示合計的負載；可以對照列表上的開始時間與執行時間，看哪些執行同時在跑。所用 GPU 的功耗（附耗電量）與溫度也是整張 GPU 的，標題會寫明。圖表在一頁內放不下清楚的高度時會分頁，分隔線標出目前頁數，用 `↑` / `↓` 換頁。`/` 依名稱或 PID 篩選執行。`g` / `G` 跳到列表的最上面／最下面。`Space` 勾選一次執行，`a` 勾選所有已結束的執行，`d` 在確認後刪除勾選的執行（沒有勾選時刪除選取的那一筆）；仍在執行的會保留。

<img src="images/screenshots/workstation-process-history.png" alt="程序歷史列出 GPU 程序的執行：開始時間、PID、名稱、GPU、執行時間、GPU 記憶體與 RAM 峰值、GPU 與 CPU 使用率，以及執行中或已結束的狀態" width="100%">

<img src="images/screenshots/workstation-process-run.png" alt="打開的一次執行：PID、名稱、GPU、開始、結束、執行時間與使用者，接著是 CPU、記憶體、GPU 使用率、GPU 記憶體、執行緒與開啟的檔案、磁碟與網路的圖表" width="100%">

<sub>這次執行的目錄、程式、cgroup 與命令列已遮蔽。</sub>

## 能力

- **一台機器多張 GPU。** 已在 DGX Spark（GB10）與裝有 RTX 5080 和 RTX 3060 的工作站上測試。每張 GPU 的編號旁附上型號（`GPU 0 · RTX 5080`），並有自己的顏色，在每個畫面都一樣。編號與驅動程式一致，也就是 `nvidia-smi` 顯示的編號；CUDA 預設把最快的 GPU 排在第一個，除非設定 `CUDA_DEVICE_ORDER=PCI_BUS_ID`，所以工作裡的 `cuda:0` 不一定是 `GPU 0`。
- **歷史留得久，檔案很小。** 每一秒都記錄下來，並壓縮到每個數值只用幾個位元：在有兩張 GPU 的工作站上一天約 2 MB。以秒為單位的紀錄約保留一週，以分鐘為單位的保留數個月，以一刻鐘為單位的保留數年，全部放在一個最多約 40 MB 的檔案裡，重開程式或重開機都還在。程序歷史列出最新的 512 次執行。dgxtop 在執行期間記錄。
- **輕量。** 以 Rust 撰寫。預設每秒讀取一次（`+` / `-` 調整，最快 0.1 秒），GPU 較慢的數值只在你看的時候才讀，也只重畫有變化的部分：在有兩張 GPU 的工作站上連同流動的圖表大約用掉一顆 CPU 核心的 3 %。動態效果最高每秒 60 格。
- **任何終端尺寸。** 寬版、單欄與精簡版面，最小到 40×10。視窗小的時候，畫面會多分幾頁，而不是少顯示內容；一行放不下時，會省略最後整個數值，不會只切掉一半。支援鍵盤與滑鼠，有四種配色主題。
- **隱私。** 不連網，也不回傳任何資料。設定與歷史是只有你能讀的檔案。程序歷史會保存 GPU 程序的命令列、工作目錄與程式；環境變數從不儲存。
- **安全的程序操作。** 只能操作自己的程序（以 `sudo` 執行時，是執行 `sudo` 的那位使用者的程序；直接以 root 登入則不能操作），而且要在確認之後才執行。訊號經由 pidfd 送給你看到並選取的那個程序，不會誤送到重複使用的 PID。`--read-only` 可以關閉程序操作。
- **安全升級。** 安裝程式會驗證每個下載的檔案，並保留上一版，一個指令就能還原。

## 架構

dgxtop 是單一程式。每個 Adapter 在自己的執行緒中讀取一部分硬體，讀值沿著資料路徑往下流，Manager 再把它們整理成畫面要繪製的內容。

```mermaid
flowchart LR
    kernel["Linux 核心<br/>NVIDIA 驅動"] --> adapters["Adapters<br/>各自一個執行緒"]
    adapters --> collectors[Collectors]
    collectors --> state["State<br/>只在記憶體"]
    state --> history[History]
    history --> compression["Compression<br/>每一秒，壓縮保存"]
    history --> store[("Store<br/>SQLite 與檔案")]
    state --> manager[Manager]
    history --> manager
    manager --> viewer["Viewer<br/>Ratatui"]
    viewer -. 按鍵與滑鼠 .-> manager
    manager -. 確認後的 K 或 F9 .-> actions["程序操作<br/>pidfd"]
```

| 元件 | 功能 |
|---|---|
| Adapters | 讀取硬體：`/proc`、hwmon、thermal zone、powercap、GPU 的 NVML、網路與檔案系統，各自在一個執行緒中執行。驅動程式或失效的掛載點可能卡住，因此 NVML 與檔案系統在子程序中讀取。唯讀的探測器會追蹤每個 GPU 程序。 |
| Collectors | 由讀值算出後續的數字：計數器的速率、由多個感測器合成的一個值，每個程序一列。 |
| State | 保存即時快照與短期趨勢，只放在記憶體中，並為每個值挑選最佳來源。 |
| History | 保存總覽歷史與程序歷史，並決定保留什麼、淘汰什麼。 |
| Compression | 把一秒一秒的紀錄壓縮到每個數值只用幾個位元，並解開圖表要顯示的部分。 |
| Store | 讀寫 SQLite 資料庫與檔案，只執行收到的請求。 |
| Manager | 單一執行緒：決定讀什麼、收下讀到的值、套用設定、轉交你下的指令，並產生畫面資料。 |
| Viewer | 用 Manager 產生的畫面資料，以 Ratatui 繪製畫面，並把按鍵與滑鼠點擊轉成指令。 |
| Runtime | 執行各個 adapter 的執行緒，子程序卡住或當掉時換一個新的；另外管理終端、訊號與日誌。 |

專案頁面上的[技術深入解析](https://dennysora.me/zh-hant/projects/tools/dgxtop/#architecture)先跟著一筆資料從核心走到畫面，再說明 adapter 子程序、來源仲裁、分層歷史、程序歷史、GPU 記憶體的配色、安全的程序操作、上限與過載，以及磁碟上的檔案，每一節都附圖。

<details>
<summary>程式碼結構</summary>

程式碼是 11 個 crate 組成的 Rust workspace，圍繞一個共用的契約 crate。

| Crate | 內容 |
|---|---|
| `dgxtop` | 主程式：命令列、模式、啟動與組裝 |
| `dgxtop-core` | 共用型別：指標、指令、畫面資料與元件之間的介面 |
| `dgxtop-runtime` | Adapter 的執行緒與子程序、終端、訊號、日誌與時鐘 |
| `dgxtop-adapters` | procfs、hwmon、thermal、powercap、NVML、網路、檔案系統、程序探測與程序操作 |
| `dgxtop-collectors` | 由讀值算出的數字：速率、加總與程序表 |
| `dgxtop-state` | 即時快照、每個值的最佳來源與短期趨勢 |
| `dgxtop-history` | 總覽歷史、程序歷史與各自保留的內容 |
| `dgxtop-compression` | 壓縮後的紀錄，每個數值只用幾個位元 |
| `dgxtop-store` | SQLite 資料庫與檔案 |
| `dgxtop-manager` | 把一切組合起來的單一執行緒：排程、設定、指令與畫面資料 |
| `dgxtop-ui` | 畫面、元件與按鍵對應 |

</details>

## 使用方式

```bash
dgxtop                       # 即時監控
dgxtop -i 0.5                # 本次每 0.5 秒採樣（不更改已保存的設定）
dgxtop -t amber              # 本次的配色主題：dark、cyan、green 或 amber
dgxtop --no-gpu              # 不讀取 GPU
dgxtop --read-only           # 不允許程序操作
sudo -H dgxtop --any-user    # K／F9 可結束任何使用者的程序，如同以 root 執行的 htop
dgxtop --replay demo.json    # 播放一段錄製：模擬資料、唯讀、不留下任何東西
dgxtop --check-config        # 列出每一項設定，以及設定檔中不合的值
dgxtop --diagnostics-json    # 以 JSON 輸出版本、檔案位置，以及每個來源在這台機器上找到或缺少什麼
dgxtop --snapshot-json       # 以 JSON 輸出目前所有指標與 GPU 程序後結束
dgxtop --snapshot-json --redact   # 同上，但可以分享：不含主機、硬體與使用者的名稱
dgxtop --events-json         # 以附有說明的 JSON 輸出這台機器出過的問題
dgxtop --version --verbose   # 版本、commit、工具鏈、target、SQLite runtime
```

**給腳本用的快照：** `--snapshot-json` 會在三分之一秒內把所有東西讀兩次（讓速率有值），在標準輸出印出一份 JSON 後結束。它不寫任何檔案，可以和執行中的 dgxtop 同時跑，也不會動到任何程序。沒有數值的指標會印成 `null` 並附上原因，不會印成 0；程序的命令列不會輸出。例如：`dgxtop --snapshot-json | jq '.processes'`。

快照裡有主機名稱、GPU 的 UUID、掛載點、網路介面，以及每個 GPU 程序的名稱與擁有者的登入名稱。要貼到 issue 或聊天室時，請加上 `--redact`：主機名稱與 id、GPU 的 UUID 與序號、掛載點與其他路徑、介面名稱、程序名稱與登入名稱都會被拿掉，所有數值照舊。GPU 在每個出現的地方都改寫成 `GPU-redacted-0`，所以每項指標與每個程序仍然對得上自己的 GPU；文件會標示 `"redacted": true`。

**給人或語言模型看的事件：** `--events-json` 會印出每個事件、停機前的最後幾分鐘、線索、系統原本的日誌，以及閱讀方式。它可以和執行中的 dgxtop 同時跑；dgxtop 還沒有留下紀錄時，只讀系統日誌。日誌內容可能含有使用者、程式名稱與位址，分享前請先看過。

**CPU 功率與總功率：** 請以 `sudo` 啟動 dgxtop，以讀取需要 root 權限的 CPU 功率資料。Linux 的 powercap/RAPL 能量計數器通常只允許 root 讀取；缺少權限時，即使 GPU 功率正常，CPU 功率與 CPU＋GPU 總功率仍會隱藏。

```bash
sudo -H "$HOME/.local/bin/dgxtop"  # 透過上面的安裝程式安裝
sudo -H ./target/release/dgxtop   # 從原始碼建置；在專案目錄執行
```

硬體與驅動仍須提供 CPU 功率資料，且每張 GPU 都能回報功率，才會顯示總值；`sudo` 無法補上不存在的感測器。使用預設路徑時，上述指令會採用 root 的設定與歷史。結束程序（`K`／`F9`）會代表執行 `sudo` 的使用者：只能結束該使用者的程序，不會碰到 root 或其他使用者的程序；沒有經過 `sudo` 的 root 工作階段不能結束程序。加上 `--any-user` 可在該次執行解除這項限制，就像以 root 執行的 `htop`：`K`／`F9` 可結束系統允許 root 送出訊號的任何程序，包括 root、其他使用者與容器裡的程序；PID 1 與 dgxtop 自己的程序仍受保護，標題列會顯示 `ANY-USER`。

`--config` 與 `--state-dir` 以絕對路徑指定設定檔與狀態目錄。命令列參數只在本次執行時覆寫已保存的設定。

每個面板的標題右側列出它自己的按鍵，有分頁的畫面則在頁面上方的分隔線列出換頁按鍵；底部只保留全域按鍵。鍵盤沒有方向鍵時，`h` / `j` / `k` / `l` 代替 `←` / `↓` / `↑` / `→`，`Ctrl-U` / `Ctrl-D` 代替 `PgUp` / `PgDn`，`<` / `>` 代替 `Home` / `End`。

| 按鍵 | 動作 |
|---|---|
| `1`–`7`、`Tab`、`Shift-Tab` | 總覽、GPU、總覽歷史、GPU 歷史、系統、程序歷史、設定（也可按 `F2`） |
| `0` | 即時畫面：每張 GPU 以大字顯示，站遠也看得清楚（`0`、`Esc` 或任一畫面的鍵返回） |
| `q`、`Ctrl-C` | 離開（輸入篩選時 `q` 是文字；`Ctrl-C` 一律離開） |
| `+` / `-` | 加快／放慢採樣 |
| `j`/`k`、方向鍵、`PgUp`/`PgDn`（`Ctrl-U`/`Ctrl-D`）、`Home`/`End`（`<`/`>`） | 在總覽與設定頁移動選取 |
| `c` | 顯示／隱藏 CPU 感測器與各核心長條（也可點擊 CPU 面板） |
| `i` / `n`、`o` | 把總覽的磁碟 I/O／網路面板折疊成一行，或全部展開（重啟後保留） |
| `[` / `]` | 捲動記憶體面板中的 GPU 程序；在歷史畫面與打開的執行中：往回／往後看（滾輪左右滾動也可以） |
| 點歷史圖表、`Esc` | 放大滑鼠所在的時間；回到現在 |
| `z` | 讓 GPU 程序表暫時佔滿整個總覽，或恢復原狀（`Esc` 也可以） |
| `s` / `r` | 下一個排序欄位／反轉順序 |
| `g` | 循環切換 GPU 篩選（全部 → 各張 GPU） |
| `/` | 依名稱或 PID 篩選程序或程序歷史的執行（`Enter` 套用、`Esc` 清除；`Ctrl-B`/`Ctrl-F`/`Ctrl-A`/`Ctrl-E` 移動游標） |
| `K` / `F9` | 以 SIGTERM／SIGKILL 結束選取的程序（需要確認） |
| `f`、`Esc` | 打開最後一行訊息所說的那次執行；把訊息隱藏 |
| `y`/`Enter`、`n`/`Esc` | 回答詢問：執行／不執行 |
| `h`/`l`、`←`/`→` | GPU 頁面切換上一張／下一張 GPU；歷史畫面的上一個／下一個長條大小（也可用 `W` / `w`） |
| `k`/`j`、`↑`/`↓` | GPU 頁面與打開的執行的上一頁／下一頁；程序歷史列表的上一筆／下一筆執行；GPU 歷史在 `GPU Overview` 與每張 GPU 之間切換；總覽歷史的圖表放不下時捲動 |
| `PgUp`/`PgDn`、`Ctrl-U`/`Ctrl-D` | GPU 頁面與打開的執行的上一頁／下一頁；總覽歷史或 GPU 歷史的圖表放不下時捲動 |
| `g`/`Home`/`<`、`G`/`End`/`>` | 程序歷史列表的最上面／最下面；打開的執行與 GPU 頁面的第一頁／最後一頁；總覽歷史與 GPU 歷史的第一組／最後一組圖表 |
| `c`/`m`/`t`/`p`/`i`/`n`、`o` | 把總覽歷史的面板折疊成標題列（CPU、記憶體、溫度、功耗、磁碟、網路），或全部展開（重啟後保留） |
| `u`/`v`/`t`/`p`、`o` | 把 GPU 歷史的面板折疊成標題列（使用率、記憶體、溫度、功耗），或全部展開（重啟後保留） |
| `s` | 收起／顯示總覽歷史記憶體面板的壓力圖（`some`、`full`）（重啟後保留） |
| `Enter` | 在程序歷史中打開或關閉選取的執行 |
| `h`/`l`、`j`/`k`、`Enter`、`y` | 在系統頁：上一頁／下一頁；選取事件、打開或關閉、複製成 JSON |
| `e` / `y` | 顯示打開的執行的完整命令列／複製（OSC 52） |
| `Space` | 在程序歷史中勾選／取消勾選選取的執行 |
| `h`/`l`、`←`/`→`、`Space` | 在設定頁：選取項目的前一個／後一個值；`Space` 依序輪換 |
| `a` | 在程序歷史中勾選所有已結束的執行，或全部取消（`Esc` 清除勾選） |
| `d`、`Delete` | 從程序歷史刪除勾選的執行，沒有勾選時刪除選取的執行（需要確認；仍在執行的會保留） |

## 設定與檔案

| 用途 | 位置 |
|---|---|
| 設定與折疊的面板 | `$XDG_CONFIG_HOME/dgxtop/v2/config.json`（`~/.config/dgxtop/v2/config.json`） |
| 總覽歷史、GPU 歷史與程序歷史（最多約 40 MB） | `$XDG_STATE_HOME/dgxtop/v2/recorded.sqlite3`（`~/.local/state/...`） |
| 機器出過的問題，以及它最近 15 分鐘的狀態 | `$XDG_STATE_HOME/dgxtop/v2/events.sqlite3` |
| 日誌與執行個體鎖 | `$XDG_STATE_HOME/dgxtop/v2/dgxtop.log`、`instance.lock` |

目錄以 `0700`、檔案以 `0600` 建立。歷史滿了時，最舊的資料先讓出空間：一週前的秒紀錄先走，分鐘紀錄留下；程序歷史中則是最久沒出現的已結束執行。dgxtop 不會刪除這些檔案：損壞或格式不同而不能用的資料庫會改名為 `<檔名>.unusable`（只留最近一個），再建立新的。2.7 以前版本的紀錄（`history_tiers.sqlite3`、`process_history.sqlite3`、`history.sqlite3` 與 `process_recent.json`）會轉進新檔案一次，之後檔名加上 `.before-3`；`audit.sqlite3` 是 2.7.0 以前的程序操作紀錄，已不再使用，會留在原處。

`config.json` 只需要寫出與預設不同的項目；`dgxtop --check-config` 會列出每一項設定。dgxtop 不認得的名稱會略過；不合的值會指出來，並說明改用哪個預設值。舊版保存的設定仍然有效；第一次儲存變更時，舊檔會留存為 `config.json.before-3`，無法讀取的檔案則留存為 `config.json.unusable`。dgxtop v1 的設定檔 `~/.config/dgxtop/config.json` 不會被讀取，也不會被更動。

## 授權

Apache-2.0，見 [LICENSE](../LICENSE)。
