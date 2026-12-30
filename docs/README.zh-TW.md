<div align="center">

# dgxtop

**GPU 現在在做什麼、昨晚做了什麼、機器為什麼突然關機，一眼就懂。**

Linux 終端機上的 NVIDIA GPU 監控工具，為 DGX Spark 打造，一般工作站也好用。

[English](../README.md) · [日本語](README.ja.md) · [專案頁](https://dennysora.me/en/projects/tools/dgxtop/) · [版本發佈](https://github.com/DennySORA/dgxtop/releases)

<img src="images/tour.gif" alt="在雙 GPU 工作站上瀏覽 dgxtop：即時大字畫面、總覽、GPU、系統頁的負載、溫度與錯誤、GPU 歷史，以及程序歷史與打開的一次算圖" width="100%">

<sub>雙 GPU 工作站的日常工作，用半分鐘看完 dgxtop。畫面下方會顯示正在按的鍵。</sub>

</div>

多數監控工具只看現在，看完就忘。dgxtop 還會**記住**每顆 GPU 的每一秒、每個 GPU 工作從開始到結束，以及每次異常前後幾小時的狀況。

- **是誰佔用 GPU 記憶體？** 每個工作有自己的顏色，在長條、圖表和清單裡都一樣。
- **昨晚的訓練怎麼了？** 打開那次執行，看它跑多久、怎麼結束，還有逐秒的圖表。
- **這台機器出過什麼錯？** dgxtop 會自動從系統日誌收集錯誤、分好類，並用白話說明每一個是什麼意思。
- **機器為什麼突然關機、GPU 為什麼卡死？** dgxtop 就像飛航紀錄器，會指出哪個程式卡在驅動程式的哪裡、當時有什麼不一樣，並列出最可疑的零件。
- **會很吃資源嗎？** 兩顆 GPU 忙碌時，約用一顆 CPU 核心的 3 %、75 MB 記憶體。

**3.4 新功能：** 機器什麼時候忙、為什麼忙，現在都在 **System** 一頁看完；挑好的時間在每個圖表頁都適用。數字鍵有調整。[完整變更（英文）](releases/v3.4.0.md)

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
| `1` … `6` | 由左到右的六個頁面 |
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

<img src="images/processes.gif" alt="操作 GPU 程序清單：佔滿畫面、依 GPU 與 CPU 使用率排序、只看一顆 GPU、用名稱尋找，最後選一個程序，結束前 dgxtop 會先問" width="100%">

<sub>`z` 佔滿畫面 · `s` 排序 · `g` 只看一顆 GPU · `/` 用名稱尋找 · `K` 結束程序，會先問</sub>

### 遠遠就看得到 · `0`

<img src="images/live.gif" alt="兩顆 GPU 的即時畫面：發光的大字，一顆 99 %，另一顆只有幾 %，極光前方是最近幾分鐘的天際線" width="100%">

大字使用率、佔用最多記憶體的工作，還有像城市天際線一樣的最近幾分鐘。負載越高，背景的極光越亮。

### 回到過去 · `3` 與 `4`

<img src="images/system-load.png" alt="系統頁的 Load：將近兩小時的圖表，有 CPU、誰佔用記憶體與等了多久、整機功耗與用電量、三顆硬碟的忙碌程度與最忙那顆的讀寫、網路收發；右側是記憶體細項、每顆硬碟與每個網路介面" width="100%">

`3` 看整台機器什麼時候在忙、忙什麼：CPU、誰佔用記憶體、功耗與用電量、硬碟、網路。按 `→` 到下一頁，看每個零件多熱、風扇轉多快。`4` 看 GPU，可以並排，也可以只看一顆（`←` / `→`）。

<img src="images/gpu-history.png" alt="GPU 歷史的 GPU Overview：兩顆 GPU 的使用率、記憶體、溫度與功耗並排" width="100%">

一格可以是一秒，也可以是一天。`Shift` 加 `←` / `→` 切換，`[` / `]` 往前、往後，點一下圖表可以放大看，`Esc` 回到現在。挑好的時間，兩頁都適用。

<img src="images/history.gif" alt="回到過去：把每格時間拉長、點一下 CPU 的高峰、再往前看，接著看同一段時間的溫度與 GPU，最後回到現在" width="100%">

<sub>`3` 系統 · `Shift`+`→` 每格時間拉長 · 點一下高峰 · `[` 往前 · `→` 和 `4` 看其他頁的同一段時間 · `Esc` 回到現在</sub>

逐秒的紀錄約保留一週，每分鐘的保留數月，每一刻鐘的保留數年。這些歷史紀錄共用一個最多約 40 MB 的檔案，黑盒子另存一個檔案。dgxtop 開著的時候才會記錄。

### 查出工作怎麼結束的 · `5`

<img src="images/run.png" alt="打開一次算圖工作：開始時間、指令，以及 CPU、記憶體、GPU、功耗、溫度、執行緒、檔案、硬碟與網路的圖表" width="100%">

每個用過 GPU 的程序都會列在這裡：何時開始、跑了多久、記憶體最高用到多少、怎麼結束。結束原因包括正常結束、錯誤碼、訊號、記憶體不足、GPU 錯誤或機器重開。`Enter` 打開，看它的指令與圖表；`e` 顯示完整指令，`y` 複製；`Space` 標記，`d` 刪除。

<img src="images/run.gif" alt="找一次執行：在所有用過 GPU 的程序裡尋找 blender，打開其中一次，把每格改成一秒，再翻到下一頁看更多圖表" width="100%">

<sub>`5` 程序歷史 · `/` 用名稱尋找 · `Enter` 打開 · `Shift`+`→` 改變每格時間 · `↓` 更多圖表 · `Esc` 返回</sub>

### 自動收集錯誤日誌 · `3`

<img src="images/errors.png" alt="工作站的「GPU & driver」頁：九項問題依日期排列並標出次數，NVIDIA 驅動程式的都有標記，下方是每天的圖表；右側是選取項目，有驅動程式自己寫的內容、版本與搜尋用字" width="100%">

<sub>這是一台工作站的真實紀錄，從系統日誌裡找出來的。</sub>

不用再自己翻 `journalctl` 和 `dmesg`。dgxtop 會讀系統日誌，挑出重要的，分頁放好（`←` / `→` 切換）並保存。就算系統已經把自己的日誌清掉，這裡還是找得到：

| 頁面 | 收集什麼 | 保存 |
|---|---|---|
| `Crashes & hangs`（當機與卡死） | 突然停機、核心當機、系統卡死 | 永久 |
| `GPU & driver`（GPU 與驅動） | GPU 本身故障 | 永久 |
| | 驅動程式的錯誤、程式在 GPU 上出錯、GPU 因過熱或供電而降速 | 90 天 |
| `Hardware & kernel`（硬體與核心） | CPU、記憶體、硬碟、檔案系統錯誤，電壓警報，CPU 與 GPU 功耗上限變更 | 永久 |
| | 已修正的 PCIe 錯誤、CPU 過熱 | 90 天 |
| | 核心的其他錯誤 | 30 天 |
| `Apps & services`（程式與服務） | 記憶體不足 | 永久 |
| | 程式崩潰、服務失敗 | 30 天 |

頁名旁的數字是那一頁有幾項問題：最近 7 天內機器或零件出過故障是紅色，這幾天的其他問題是黃色，更早的是灰色。左邊是清單，右邊就是選取項目的全部說明：它是什麼意思、可疑的零件、日誌裡有用的那幾行、軟體版本、可以拿去搜尋的字，以及該回報到哪裡。每種零件在任何地方都是同一個顏色，句子裡提到故障一律是紅色。

同一個問題連續發生只佔一列，標上 `×N` 和首次、最近發生的時間，用 `[` / `]` 可以逐次查看。清單下方的長條圖顯示它們發生在哪幾天。和 NVIDIA 驅動程式有關的會標上 `◆`，按 `Enter` 則讓選取的問題佔滿整個畫面。

dgxtop 沒開的時候、甚至安裝之前發生的，也找得到，系統日誌保留到哪裡，就能查到哪裡。Linux 只讓 root 以及 `adm`、`systemd-journal` 群組讀取這些日誌。

**整包匯出。** 按 `e`，或到 **Settings → Error report**，就會把這台機器的錯誤整理成一包，放在 `~/dgxtop-reports`，有資料夾也有 `.tar.gz`。裡面先是一份說明，列出有哪些問題和線索；再來是全部事件，以及每個嚴重問題前後的核心與系統日誌、所有讀數的表格。它是寫給沒看過這台機器的人或 AI 看的。腳本可以用 `dgxtop --export-report`。

`y` 把單筆事件複製成附說明的 JSON，`dgxtop --events-json` 列出全部事件。在同一個資料目錄下，把 `dgxtop --incident-json NUMBER` 的 `NUMBER` 換成異常事件的 `number`，就能逐筆匯出事件前後的所有讀數，並查看中斷次數。

### 回看異常前後的狀況 · `3` 再按 `t`

<img src="images/replay.gif" alt="回看一次卡死：從問題清單打開前後幾小時的時間軸，一步步放大，直到看見兩顆 GPU 的讀數中斷、CPU 還在跑，最後把某一刻的所有讀數列成表格" width="100%">

<sub>`↓` 選一個問題 · `t` 時間軸 · `a` 填滿 · `Shift`+`←` 放大 · 點一下某個時間 · `Enter` 當時的所有讀數</sub>

在 **System → Load** 或 **Machine** 按 `t`，就能看最近 **24 小時**的時間軸。在事件清單選取異常後按 `t`，則能看**事發前後各 6 小時**，還沒過完就看到現在為止。同一列有多次錯誤時，從第一次發生前 6 小時保留到最後一次發生後 6 小時。突然關機會保留到下一次開機後 6 小時，正常重開機不會額外保留讀數。

下次啟動時，dgxtop 會核對系統日誌，保留現有的讀數並繼續記錄。電腦關機或 dgxtop 沒執行的時段會留白，無法事後補測。多筆事件的時間重疊時，同一份讀數只存一次，直到所有相關事件都過期。

有變化的數值畫成圖，功耗、電壓、負載、溫度、風扇、記憶體、等待與硬碟各有自己的標題；沒有變化的直接寫在 **Held steady** 裡。這段時間發生過的問題就列在圖表旁邊。按 `Enter` 會把游標當時的所有讀數列成表格：GPU 並排比較，每個 CPU 核心、硬碟、檔案系統與網路介面各佔一列。

按 `a` 讓有紀錄的時段填滿圖表。放大到一小時以內就能逐筆查看，對照磁碟讀寫量、IOPS、佇列深度、等待時間和 CPU、記憶體、I/O 壓力。壓力數值代表整台機器。

**events file** 是事件資料庫的大小，後面是依近期的記錄速度估算一天的讀數會佔多少空間，未計入索引和交易日誌。實際磁碟寫入量可能更高。

### 查出 GPU 為什麼卡死、機器為什麼突然關機 · `3`

<img src="images/standstill.png" alt="打開一次卡死：blender 卡在 NVIDIA 驅動程式的某個函式十分鐘，六個程式在等；還有呼叫來源、嫌疑（軟體與硬碟）和九條線索，以及卡死前五分鐘的圖表：功耗、電壓、負載、溫度、記憶體與最忙的程式" width="100%">

<sub>真實案例：一個程式卡死在 GPU 驅動程式裡，機器只能重開。</sub>

dgxtop 平時每 10 秒、高負載時每 2 秒寫入功耗尖峰、電壓與溫度等關鍵讀數。包含最忙程式的詳細快照，平時每分鐘、高負載時每 10 秒存一次。出事時，它會把這些讀數和系統寫的內容放在一起：

- **卡在哪裡。** 哪個程式、卡在驅動程式或核心的哪個函式、是誰呼叫的，還有哪些程式只是在等它。
- **當時有什麼不一樣。** GPU 記憶體是不是滿了、平常多久才滿一次，哪些程式剛開始用 GPU，之前驅動程式有沒有報錯，還有哪些讀數高到很少見。
- **最可疑的零件**和各自的理由：電源供應器、市電、主機板、CPU、記憶體、GPU、硬碟、散熱或軟體。
- **接下來怎麼查。** 驅動程式與核心的版本、可以拿去搜尋的字、該回報到哪裡。就算是還沒有人遇過的問題，也有東西可以查。

按 `t` 看完整時間軸。打開突然停機的事件，就能比較歷次停機前有哪些共同的程式和負載。卡死或核心當機後重開的事件會分開比較。舊事件可能缺少讀數，畫面會列出有多少次能拿來比較。

### 從此刻到過去幾天的功耗與電壓 · `3` 再按 `p`

<img src="images/power.gif" alt="查看功耗：CPU 與兩顆 GPU 的最後 30 秒，停住畫面逐筆查看，再拉長到幾分鐘並看用了多少電，點一下放大，最後返回" width="100%">

<sub>`p` 功耗 · `Enter` 停住畫面 · `,` 往前一筆 · `Shift`+`→` 看更久 · 點一下圖表放大 · `Esc` 返回</sub>

**Power** 顯示每個零件和每一路電壓的最後 30 秒。按 `Shift+→` 會接著看先前記錄的幾小時、幾天，每格的時間和其他圖表一樣；按 `Shift+←` 回到最後 30 秒。在別頁挑過時間，這裡就直接顯示那段時間。圖表旁邊列出各零件用了多少電，以及尖峰離當時的功耗上限有多近。

打開留有快速紀錄的停機事件再按 `p`，就能看停機前最後幾秒。點選功耗尖峰或電壓波動，會顯示當時的讀數，以及其他零件在那之前最近一次的讀數。圓點表示缺少資料。每條曲線的刻度各自獨立，各裝置也可能在不同時間達到尖峰。

- CPU 和主機板各自約每 50 毫秒讀取一次。CPU 封裝功耗是畫面所列實際區間的平均值。主機板感測器更新可能慢得多，紀錄會保留各路具名電壓、變動範圍和晶片回報的警報。
- GPU 讀數保留驅動程式提供的時間，精確到微秒。顯卡閒置時讀數可能較少。持續收不到樣本時，dgxtop 會嘗試改讀附時間的瞬間功耗，並標明來源。驅動程式卡住時，其他裝置仍會繼續記錄。
- 硬體支援時，約每秒讀取一次 CPU 與 GPU 功耗上限。**Hardware & kernel** 會保留變更前後的數值、讀取時間和附近的本機日誌。光靠時間相近的指令或裝置交接紀錄，還無法確定變更原因。

只有 dgxtop 正在監看這台機器時才會記錄。開啟磁碟歷史紀錄後，約每 100 毫秒同步一批資料，下次開機時會把最後留存的讀數附到停機事件。斷電仍可能讓最後一批資料遺失，感測器兩次更新之間的短暫壓降也可能看不到。單靠這些讀數無法確定供電故障的原因。

按 `y` 把整段紀錄複製成 JSON。若終端機不接受大量剪貼簿資料，匯出的本機報告也會把這次開機的快速紀錄存進 `power.json`，各次停機留存的紀錄則在 `events.json`。

### 認識你的硬體 · `2` 與 `3`

<img src="images/gpu.png" alt="RTX 5080 的 GPU 頁：狀態、引擎、著色器活動、時脈、記憶體、PCIe、溫度上限、功耗、CUDA、驅動程式與韌體" width="100%">

`2` 顯示 GPU 願意說的一切：時脈為什麼被壓低、壓了多久、著色器在忙什麼，還有 PCIe、各種上限、風扇、CUDA、驅動程式與韌體。

<img src="images/system-machine.png" alt="系統頁的 Machine：將近兩小時的七個溫度與五個風扇；右側是核心的計數、主機板、處理器與系統" width="100%">

`3` 的第二頁 **Machine** 顯示這台機器回報的每個溫度與風扇、核心的計數，以及主機板、處理器和系統是哪一款。剛裝好時，圖表會先用幾秒一格，馬上就有東西可看。硬體沒有提供的數值不會留空行。

### 重要的事才提醒

畫面最下面安靜的一行字，不跳視窗，也沒有聲音：

- GPU 因為過熱或供電而降速，或驅動程式回報 GPU 錯誤，都用白話說明；
- 跑很久的工作停住了，卻還佔著 GPU 記憶體；
- 照目前的速度，記憶體、GPU 記憶體或硬碟幾小時內會滿；
- 跑很久的工作失敗了，或機器先前突然停機。

`Esc` 隱藏，`f` 打開它說的那次執行。

## 為 DGX Spark 打造

<img src="images/dgx-spark.png" alt="DGX Spark 總覽：統一記憶體分成系統與兩個 GPU 工作，GB10 使用率 96 %" width="100%">

DGX Spark 的 CPU 和 GPU 共用同一塊記憶體，單看「VRAM」會誤判。dgxtop 把它分成系統和每個 GPU 工作各用多少，並顯示還剩多少。它也認得 GB10 的核心叢集、兩顆風扇、NVLink-C2C 與 DGX 版本，並提供原生 aarch64 版。

## 所有按鍵

<details>
<summary>展開表格</summary>

| 按鍵 | 功能 |
|---|---|
| **任何頁面** | |
| `1`–`6`、`Tab`、`Shift-Tab` | 總覽、GPU、系統、GPU 歷史、程序歷史、設定（也可按 `F2`） |
| `0` | 即時大字畫面 |
| `+` / `-` | 讀取得更勤或更少，從每秒十次到每分鐘一次 |
| `f`、`Esc` | 打開最下面那行提醒說的內容；隱藏它 |
| `q`、`Ctrl-C` | 離開 |
| `←` / `→` | 換到旁邊那個：另一顆 GPU、另一頁或另一個值 |
| `↑` / `↓` | 在清單裡移動，或往下捲 |
| `Shift+←` / `Shift+→` | 在圖表裡：看較短或較長的時間（`z` / `Z` 也可以） |
| `[` / `]` | 在圖表裡：往前或往後 |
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
| **系統** | |
| `←` / `→` | 負載、機器、當機與卡死、GPU 與驅動、硬體與核心、程式與服務、功耗、時間軸 |
| `Shift+←` / `Shift+→`、`[` / `]`、點擊、`Esc` | 在 Load、Machine 與 Power：每格時間變短或變長；往前或往後；放大看；回到現在 |
| `↑` / `↓`、`Enter`、`y` | 選取問題；打開；複製給人或 AI 看 |
| `[` / `]`、`Shift+←` / `Shift+→` | 在問題清單：標著 `×N` 的那一列往前或往後看一次；長條圖顯示較少或較多天 |
| `PgUp` / `PgDn` | 翻閱選取問題的說明 |
| `e` | 把所有錯誤資料匯出成一包 |
| `t` | 從 Load 或 Machine 回看最近 24 小時，或從選取的異常事件回看前後各 6 小時 |
| **功耗（Power）** | |
| 在 Load 或 Machine 按 `p` | 最後 30 秒，或在別頁挑的那段時間 |
| 在有快速紀錄的停機事件按 `p` | 查看留存的功耗紀錄 |
| `Shift+→` / `Shift+←`、`Esc` | 從最後 30 秒進入先前的紀錄；再回來 |
| `Enter`、點擊圖表 | 固定最新讀數，或查看選取位置的讀數 |
| `,` / `.`、`[` / `]`、`Home` / `End` | 前後移動一筆、一秒，或跳到第一筆、最後一筆 |
| `Enter` / `Esc`、`c`、`y` | 返回、查看最近一次上限變更、複製整段紀錄 |
| **時間軸** | |
| `a` | 將有紀錄的時段放大到整張圖 |
| `Shift+←` / `Shift+→`、點擊圖表 | 看較短或較長的時間，也可以直接點選要放大的位置 |
| `[` / `]`、`,` / `.` | 前後平移時間軸、移動游標 |
| `Enter`、`r`、`Esc` | 游標當時的所有讀數、重設時間範圍、返回 |
| **GPU 歷史** | |
| `←` / `→` | 全部 GPU 並排，或一顆一顆看 |
| `Shift+←` / `Shift+→` | 每格時間變短或變長 |
| `[` / `]`、點擊、`Esc` | 往前或往後；放大看；回到現在 |
| `u` `v` `t` `p`、`o` | 收合面板；全部展開 |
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
dgxtop --power-json              # 這次開機後最新的本機功耗與電壓快速紀錄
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
