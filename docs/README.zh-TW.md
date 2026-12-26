<div align="center">

# dgxtop

**GPU 現在在做什麼、昨晚做了什麼、機器為什麼突然關機，一眼就懂。**

Linux 終端機上的 NVIDIA GPU 監控工具，為 DGX Spark 打造，一般工作站也好用。

[English](../README.md) · [日本語](README.ja.md) · [專案頁](https://dennysora.me/en/projects/tools/dgxtop/) · [版本發佈](https://github.com/DennySORA/dgxtop/releases)

<img src="images/tour.gif" alt="在雙 GPU 工作站上瀏覽 dgxtop：即時大字畫面、總覽、GPU、兩種歷史、程序歷史與打開的一次算圖，以及系統頁" width="100%">

<sub>雙 GPU 工作站的日常工作，用半分鐘看完 dgxtop。</sub>

</div>

多數監控工具只看現在，看完就忘。dgxtop 還會**記住**每顆 GPU 的每一秒、每個 GPU 工作從開始到結束，以及每次異常前後幾小時的狀況。

- **是誰佔用 GPU 記憶體？** 每個工作有自己的顏色，在長條、圖表和清單裡都一樣。
- **昨晚的訓練怎麼了？** 打開那次執行，看它跑多久、怎麼結束，還有逐秒的圖表。
- **這台機器出過什麼錯？** dgxtop 會自動從系統日誌收集錯誤、分好類，並用白話說明每一個是什麼意思。
- **機器為什麼突然關機、GPU 為什麼卡死？** dgxtop 就像飛航紀錄器，會指出哪個程式卡在驅動程式的哪裡、當時有什麼不一樣，並列出最可疑的零件。
- **會很吃資源嗎？** 兩顆 GPU 忙碌時，約用一顆 CPU 核心的 3 %、75 MB 記憶體。

**3.0 新功能：** 滑順不跳動的新介面、即時大字畫面、逐秒歷史、自動收集的錯誤日誌、當機紀錄器、多顆 GPU 並排比較、電壓與記憶體模組溫度與風扇、不吵人的提醒，以及重寫得更輕巧的核心。[完整變更（英文）](releases/v3.0.0.md)

## 安裝

**Ubuntu、Debian 與 DGX OS**，之後跟著 `apt` 更新：

```bash
sudo curl -fsSL https://dennysora.github.io/dgxtop/dgxtop-archive-keyring.gpg -o /etc/apt/keyrings/dgxtop-archive-keyring.gpg
sudo curl -fsSL https://dennysora.github.io/dgxtop/dgxtop.sources -o /etc/apt/sources.list.d/dgxtop.sources
sudo apt update && sudo apt install dgxtop
```

**Fedora、RHEL、Rocky 與 AlmaLinux**（用 `yum` 也一樣）：

```bash
sudo curl -fsSL https://dennysora.github.io/dgxtop/dgxtop.repo -o /etc/yum.repos.d/dgxtop.repo
sudo dnf install dgxtop
```

**openSUSE：**

```bash
sudo zypper addrepo https://dennysora.github.io/dgxtop/dgxtop.repo
sudo zypper install dgxtop
```

**其他 Linux**，不需要 root：

```bash
curl -fsSL https://raw.githubusercontent.com/DennySORA/dgxtop/main/install.sh | bash
```

裝好後輸入 `dgxtop`。

支援 x86_64 與 aarch64，glibc 2.34 以上：Ubuntu 22.04、Debian 12、RHEL 9 之後的版本，以及 WSL 2。GPU 數值需要 NVIDIA 驅動程式；沒有的話，CPU、記憶體、硬碟與網路仍會顯示。安裝程式會驗證下載的檔案並保留前一版：`./install.sh --rollback` 可以換回去，`bash -s -- --version v3.0.0` 可以指定版本。從安裝程式改用套件時，請刪除 `~/.local/bin/dgxtop`，否則可能還是啟動舊的那個。

<details>
<summary>怎麼確認套件是真的？</summary>

這是作者自己的套件倉庫，不是發行版官方的。套件裡的程式和[版本發佈](https://github.com/DennySORA/dgxtop/releases)的完全相同，由 GitHub Actions 從這份原始碼建置。所有套件都用同一把金鑰簽章，沒有這個簽章，套件管理程式就會拒絕安裝。金鑰指紋是

`22ED 169B 416D 4E46 7B17  CEEE 320C F4AC 75B8 4A1D`

用這行可以核對網站提供的金鑰：

```bash
curl -fsSL https://dennysora.github.io/dgxtop/rpm/dgxtop.asc | gpg --show-keys --fingerprint
```
</details>

<details>
<summary>自己編譯</summary>

```bash
git clone https://github.com/DennySORA/dgxtop.git
cd dgxtop
cargo build --release --locked
./target/release/dgxtop
```

`rust-toolchain.toml` 已固定使用 Rust 1.100.0。
</details>

## 第一分鐘

| 按鍵 | 會看到 |
|---|---|
| `1` … `7` | 由左到右的七個頁面 |
| `0` | 即時大字畫面，從房間另一頭也看得清楚 |
| `Enter` | 打開選取的項目 |
| `Esc` | 返回 |
| `q` | 離開 |

其他不用背：每個面板的右上角都寫著自己的按鍵。也可以用滑鼠，點頁籤、點一列，或點圖表上的某個時間。

## 可以做什麼

### 一眼看完全部 · `1`

<img src="images/overview.png" alt="工作站總覽：CPU 與記憶體、99 % 的 RTX 5080 與 RTX 3060、硬碟、網路，以及各有顏色的 GPU 程序" width="100%">

每顆 GPU 的負載、記憶體、溫度、功耗、時脈與風扇，下面是硬碟、網路，以及所有使用 GPU 的程序。程序用你認得的名字顯示：`python -m vllm.entrypoints.openai.api_server` 會寫成 `vllm.api_server`，而不是 `python3`。

- `s` 排序，`/` 用名稱或 PID 尋找，`g` 只看一顆 GPU，`z` 讓程序清單佔滿畫面。
- `K` 結束程序、`F9` 強制結束，動手前一定會先問。`--read-only` 會把兩者都關掉。
- `c` 展開每個 CPU 核心。

### 遠遠就看得到 · `0`

<img src="images/live.gif" alt="兩顆 GPU 的即時畫面：發光的大字 99 % 與 0 %，極光前方是最近幾分鐘的天際線" width="100%">

大字使用率、佔用最多記憶體的工作，還有像城市天際線一樣的最近幾分鐘。負載越高，背景的極光越亮。

### 回到過去 · `3` 與 `4`

<img src="images/gpu-history.png" alt="GPU 歷史的 GPU Overview：兩顆 GPU 的使用率、記憶體、溫度與功耗並排" width="100%">

一格可以是一秒，也可以是一天。`z` / `Z` 切換粗細，`[` / `]` 往前、往後，點一下圖表可以放大看，`Esc` 回到現在。`4` 看 GPU，可以並排或只看一顆（`←` / `→`）；`3` 看整台機器：CPU、記憶體、所有溫度、功耗與用電量、硬碟、網路。

<img src="images/overview-history.png" alt="工作站的整機歷史：一個多小時的 CPU、記憶體、四種溫度、總功耗與 CPU 功耗、硬碟與網路" width="100%">

逐秒的紀錄約保留一週，每分鐘的保留數月，每一刻鐘的保留數年。這些歷史紀錄共用一個最多約 40 MB 的檔案，黑盒子另存一個檔案。dgxtop 開著的時候才會記錄。

### 查出工作怎麼結束的 · `6`

<img src="images/run.png" alt="打開一次算圖工作：開始時間、指令，以及 CPU、記憶體、GPU、功耗、溫度、執行緒、檔案、硬碟與網路的圖表" width="100%">

每個用過 GPU 的程序都會列在這裡：何時開始、跑了多久、記憶體最高用到多少、怎麼結束。結束原因包括正常結束、錯誤碼、訊號、記憶體不足、GPU 錯誤或機器重開。`Enter` 打開，看它的指令與圖表；`e` 顯示完整指令，`y` 複製；`Space` 標記，`d` 刪除。

### 自動收集錯誤日誌 · `5`

<img src="images/errors.png" alt="工作站的「GPU & driver」頁：九項問題與首次、最近發生的時間，NVIDIA 驅動程式的都有標記；下方是選取項目的版本、搜尋用字與驅動程式自己寫的內容" width="100%">

<sub>這是一台工作站的真實紀錄，從系統日誌裡找出來的。</sub>

不用再自己翻 `journalctl` 和 `dmesg`。dgxtop 會讀系統日誌，挑出重要的，分頁放好（`←` / `→` 切換）並保存。就算系統已經把自己的日誌清掉，這裡還是找得到：

| 頁面 | 收集什麼 | 保存 |
|---|---|---|
| `Crashes & hangs`（當機與卡死） | 突然停機、核心當機、系統卡死 | 永久 |
| `GPU & driver`（GPU 與驅動） | GPU 本身故障 | 永久 |
| | 驅動程式的錯誤、程式在 GPU 上出錯、GPU 因過熱或供電而降速 | 90 天 |
| `Hardware & kernel`（硬體與核心） | CPU、記憶體、硬碟、檔案系統錯誤，電壓超出範圍 | 永久 |
| | 已修正的 PCIe 錯誤、CPU 過熱 | 90 天 |
| | 核心的其他錯誤 | 30 天 |
| `Apps & services`（程式與服務） | 記憶體不足 | 永久 |
| | 程式崩潰、服務失敗 | 30 天 |

一進系統頁就是 `Machine`，最上面列出最近 7 天發現的問題，最嚴重的排最前面。同一個問題只佔一列，標出首次、最近發生的時間和次數；和 NVIDIA 驅動程式有關的會標上 `◆`。`Enter` 打開後會看到：它是什麼意思、軟體版本、可以拿去搜尋的字、該回報到哪裡，以及日誌裡有用的那幾行。

dgxtop 沒開的時候、甚至安裝之前發生的，也找得到，系統日誌保留到哪裡，就能查到哪裡。Linux 只讓 root 以及 `adm`、`systemd-journal` 群組讀取這些日誌。

**整包匯出。** 按 `e`，或到 **Settings → Error report**，就會把這台機器的錯誤整理成一包，放在 `~/dgxtop-reports`，有資料夾也有 `.tar.gz`。裡面先是一份說明，列出有哪些問題和線索；再來是全部事件，以及每個嚴重問題前後的核心與系統日誌、所有讀數的表格。它是寫給沒看過這台機器的人或 AI 看的。腳本可以用 `dgxtop --export-report`。

`y` 把單筆事件複製成附說明的 JSON，`dgxtop --events-json` 列出全部事件。在同一個資料目錄下，把 `dgxtop --incident-json NUMBER` 的 `NUMBER` 換成異常事件的 `number`，就能逐筆匯出事件前後的所有讀數，並查看中斷次數。

### 回看異常前後的狀況 · `5` 再按 `t`

在 **System → Machine** 按 `t`，就能看最近 **24 小時**的時間軸。在事件清單選取異常後按 `t`，則能看**事發前後各 6 小時**。同一列有多次錯誤時，從第一次發生前 6 小時保留到最後一次發生後 6 小時。突然關機會保留到下一次開機後 6 小時，正常重開機不會額外保留讀數。

下次啟動時，dgxtop 會核對系統日誌，保留現有的讀數並繼續記錄。電腦關機或 dgxtop 沒執行的時段會留白，無法事後補測。多筆事件的時間重疊時，同一份讀數只存一次，直到所有相關事件都過期。

按 `a` 讓有紀錄的時段填滿圖表。放大到一小時以內就能逐筆查看，對照磁碟讀寫量、IOPS、佇列深度、等待時間和 CPU、記憶體、I/O 壓力。壓力數值代表整台機器。

**Events file** 顯示事件資料庫大小。**Recent samples** 依近期的記錄速度估算一天的讀數會佔多少空間，未計入索引和交易日誌。實際磁碟寫入量可能更高。

### 查出 GPU 為什麼卡死、機器為什麼突然關機 · `5`

<img src="images/standstill.png" alt="打開一次卡死：blender 卡在 NVIDIA 驅動程式的某個函式十分鐘，六個程式在等；下方是呼叫來源、嫌疑為軟體、已滿的 GPU 記憶體等十條線索、版本、搜尋用字，以及卡死前幾分鐘的讀數" width="100%">

<sub>真實案例：一個程式卡死在 GPU 驅動程式裡，機器只能重開。</sub>

dgxtop 平時每 10 秒、高負載時每 2 秒寫入功耗尖峰、電壓與溫度等關鍵讀數。包含最忙程式的詳細快照，平時每分鐘、高負載時每 10 秒存一次。出事時，它會把這些讀數和系統寫的內容放在一起：

- **卡在哪裡。** 哪個程式、卡在驅動程式或核心的哪個函式、是誰呼叫的，還有哪些程式只是在等它。
- **當時有什麼不一樣。** GPU 記憶體是不是滿了、平常多久才滿一次，哪些程式剛開始用 GPU，之前驅動程式有沒有報錯，還有哪些讀數高到很少見。
- **最可疑的零件**和各自的理由：電源供應器、市電、主機板、CPU、記憶體、GPU、硬碟、散熱或軟體。
- **接下來怎麼查。** 驅動程式與核心的版本、可以拿去搜尋的字、該回報到哪裡。就算是還沒有人遇過的問題，也有東西可以查。

按 `t` 看完整時間軸。

> 可疑零件是線索，不是證明。短於約 20 毫秒的跳動，或兩次讀取之間的電壓下陷，是看不到的。

### 認識你的硬體 · `2` 與 `5`

<img src="images/gpu.png" alt="RTX 5080 的 GPU 頁：狀態、引擎、著色器活動、時脈、記憶體、PCIe、溫度上限、功耗、CUDA、驅動程式與韌體" width="100%">

`2` 顯示 GPU 願意說的一切：時脈為什麼被壓低、壓了多久、著色器在忙什麼，還有 PCIe、各種上限、風扇、CUDA、驅動程式與韌體。

<img src="images/system.png" alt="系統頁：最近七天發現的問題、誰佔用記憶體、九個溫度、風扇、七個電壓、核心、硬碟、網路與機器資訊" width="100%">

`5` 先顯示最近發現的問題，以及機器的其他部分：誰佔用記憶體、所有溫度、風扇與電壓、硬碟和連線。硬體沒有提供的數值不會留空行。

### 重要的事才提醒

畫面最下面安靜的一行字，不跳視窗，也沒有聲音：

- GPU 因為過熱或供電而降速，或驅動程式回報 GPU 錯誤，都用白話說明；
- 跑很久的工作停住了，卻還佔著 GPU 記憶體；
- 照目前的速度，記憶體、GPU 記憶體或硬碟幾小時內會滿；
- 跑很久的工作失敗了，或機器先前突然停機。

`Esc` 隱藏，`f` 打開它說的那次執行。

## 為 DGX Spark 打造

<img src="images/dgx-spark.png" alt="DGX Spark 總覽：統一記憶體分成系統與三個 GPU 工作，GB10 使用率 96 %" width="100%">

DGX Spark 的 CPU 和 GPU 共用同一塊記憶體，單看「VRAM」會誤判。dgxtop 把它分成系統和每個 GPU 工作各用多少，並顯示還剩多少。它也認得 GB10 的核心叢集、兩顆風扇、NVLink-C2C 與 DGX 版本，並提供原生 aarch64 版。

## 所有按鍵

<details>
<summary>展開表格</summary>

| 按鍵 | 功能 |
|---|---|
| **任何頁面** | |
| `1`–`7`、`Tab`、`Shift-Tab` | 總覽、GPU、整機歷史、GPU 歷史、系統、程序歷史、設定（也可按 `F2`） |
| `0` | 即時大字畫面 |
| `+` / `-` | 讀取得更勤或更少，從每秒十次到每分鐘一次 |
| `f`、`Esc` | 打開最下面那行提醒說的內容；隱藏它 |
| `q`、`Ctrl-C` | 離開 |
| `←` / `→` | 換到旁邊那個：另一顆 GPU、另一頁或另一個值 |
| `↑` / `↓` | 在清單裡移動，或往下捲 |
| `[` / `]`、`z` / `Z` | 在圖表裡：往前或往後、放大或縮小 |
| `h` `j` `k` `l` | 等同方向鍵，給沒有方向鍵的鍵盤 |
| **總覽** | |
| `↑` / `↓`、`Enter` | 選取程序；打開它的執行紀錄 |
| `s` / `r` | 換下一欄排序；順序反過來 |
| `g`、`/` | 只看一顆 GPU；用名稱或 PID 尋找 |
| `K` / `F9` | 結束（SIGTERM）或強制結束（SIGKILL），會先問 |
| `c`、`i`、`n`、`o` | CPU 核心；收合硬碟或網路；全部展開 |
| `z` | 程序清單佔滿畫面 |
| `←` / `→` | 記憶體面板裡的 GPU 程序，放不下時可以捲動 |
| **GPU** | |
| `←` / `→`、`↑` / `↓` | 換一顆 GPU；換頁 |
| **整機歷史、GPU 歷史** | |
| `z` / `Z` | 每格時間變短或變長 |
| `[` / `]`、點擊、`Esc` | 往前或往後；放大看；回到現在 |
| `←` / `→` | 在 GPU 歷史：全部 GPU 並排，或一顆一顆看 |
| `c` `m` `t` `p` `i` `n` / `u` `v` `t` `p`、`o` | 收合面板；全部展開 |
| `s` | 在整機歷史：記憶體壓力 |
| **系統** | |
| `←` / `→` | 機器、當機與卡死、GPU 與驅動、硬體與核心、程式與服務、時間軸 |
| `↑` / `↓`、`Enter`、`y` | 選取事件；打開；複製給人或 AI 看 |
| `e` | 把所有錯誤資料匯出成一包 |
| `t` | 從 Machine 回看最近 24 小時，或從選取的異常事件回看前後各 6 小時 |
| **時間軸** | |
| `a` | 將有紀錄的時段放大到整張圖 |
| `z` / `Z`、點擊圖表 | 放大或縮小，也可以直接點選要放大的位置 |
| `[` / `]`、`,` / `.` | 前後平移時間軸、移動游標 |
| `Enter`、`r`、`Esc` | 查看讀數、重設時間範圍、返回 |
| **程序歷史** | |
| `↑` / `↓`、`g` / `G`、`/` | 選取；第一個或最後一個；尋找 |
| `Enter`、`e`、`y` | 打開執行；完整指令；複製指令 |
| `Space`、`a`、`d` | 標記；標記所有已結束的；刪除，會先問 |
| **設定** | |
| `↑` / `↓`、`←` / `→` | 選取設定；改變它，立即生效並保存 |
| `Enter` | 在 Error report 上：開始匯出 |

</details>

## 命令列

```bash
dgxtop -i 0.5                    # 這次每秒讀兩次
dgxtop -t amber                  # 顏色：dark、cyan、green 或 amber
dgxtop --read-only               # 不能結束程序
dgxtop | less                    # 用純文字印出一次總覽，也可以存成檔案或寄出去
dgxtop --export-report           # 把這台機器的錯誤資料匯出成一包
dgxtop --events-json             # 這台機器出過的問題，給人或 AI 看
dgxtop --incident-json NUMBER    # 用 --events-json 列出的事件編號匯出異常前後的所有讀數
dgxtop --snapshot-json           # 所有數值輸出一次，給腳本用
dgxtop --snapshot-json --redact  # 同上，但去掉名稱與識別碼，適合分享
dgxtop --help                    # 其他選項
```

**用 root 執行可以看到更多。** 多數 CPU 的功耗，以及硬碟異常斷電的次數（還需要 `nvme-cli` 或 `smartmontools`），Linux 只讓 root 讀取：`sudo -H dgxtop`，用安裝程式裝的則是 `sudo -H ~/.local/bin/dgxtop`。`K` 與 `F9` 仍然只能結束你自己的程序，除非加上 `--any-user`。

## 常見問題

- **會傳資料出去嗎？** 不會。dgxtop 不使用網路，也沒有遙測。檔案都在你的機器上，只有你能讀。裡面有 GPU 程序的命令列和系統日誌，分享匯出的錯誤報告，或 `--events-json`、`--incident-json` 的輸出前，請先看過。
- **在哪些機器上測過？** DGX Spark（GB10），以及裝有 RTX 5080 與 RTX 3060 的工作站。更多 GPU 應該也能用，但這裡還沒有人測過，歡迎告訴我們結果。
- **支援 AMD 或 Intel GPU 嗎？** 不支援，可以用 [nvtop](https://github.com/Syllo/nvtop)。
- **視窗可以多小？** 40×10。視窗小時會分成更多頁，不會少掉內容。
- **哪些終端機可以用？** 幾乎都可以，不用設定。dgxtop 會自己問終端機能顯示什麼，再照著畫：顏色有 24 位元、256 色、16 色，也可以不用顏色（`NO_COLOR`）；在 Linux 純文字主控台只用它字型裡有的字元，在序列埠主控台或沒有 UTF-8 的地方只用 ASCII。走序列埠時畫面不會動，傳的資料很少。接到管線或 `TERM=dumb` 時，直接印出純文字的總覽。
- **要一直開著嗎？** 要記錄就要。讓它留在 `tmux` 裡就好。

<details>
<summary>檔案</summary>

| 內容 | 位置 |
|---|---|
| 設定 | `~/.config/dgxtop/v2/config.json` |
| 歷史 | `~/.local/state/dgxtop/v2/recorded.sqlite3` |
| 事件、最近 24 小時與異常前後的讀數 | `~/.local/state/dgxtop/v2/events.sqlite3` |
| 日誌 | `~/.local/state/dgxtop/v2/dgxtop.log` |
| 你匯出的錯誤報告 | `~/dgxtop-reports` |

會依照 `XDG_CONFIG_HOME` 與 `XDG_STATE_HOME`。第一次啟動時會接手第 2 版的紀錄，原本的檔案改以 `.before-3` 結尾保留。
</details>

圖片都是在真實機器上拍的，其中的使用者、主機、硬碟、部分程式名稱、路徑與序號已替換。

## 回報與參與

有問題，或你的 GPU 少了某個數值？請[開一個 issue](https://github.com/DennySORA/dgxtop/issues)，附上 `dgxtop --snapshot-json --redact` 的輸出。內部如何運作，請看[專案頁](https://dennysora.me/en/projects/tools/dgxtop/#architecture)。

[Apache-2.0](../LICENSE)
