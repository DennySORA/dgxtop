<div align="center">

# dgxtop

**Linux と DGX Spark の NVIDIA GPU 向けターミナルモニター**

すべての GPU、ジョブごとのメモリ使用量、マシン全体を 1 画面で。<br>
GPU ジョブは開始から終了まで、終わり方も含めて記録します。

[English](../README.md) · [繁體中文](README.zh-TW.md) · [プロジェクトページ](https://dennysora.me/ja/projects/tools/dgxtop/) · [仕組み](https://dennysora.me/ja/projects/tools/dgxtop/#architecture)

[![Release](https://img.shields.io/github/v/release/DennySORA/dgxtop)](https://github.com/DennySORA/dgxtop/releases/latest)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](../LICENSE)
[![Rust](https://img.shields.io/badge/rust-1.100.0-orange.svg)](../rust-toolchain.toml)
[![CI](https://github.com/DennySORA/dgxtop/actions/workflows/ci.yml/badge.svg)](https://github.com/DennySORA/dgxtop/actions/workflows/ci.yml)

<img src="images/screenshots/dgx-spark-overview.png" alt="DGX Spark 上の dgxtop の Overview：CPU、システムと色分けされた 2 つの GPU プロセスに分かれたユニファイドメモリ、GB10 GPU、ディスクとネットワークの表、GPU プロセス表" width="100%">

<sub>DGX Spark の Overview。GB10 は CPU とメモリを共有しているため、RAM バーにはシステムの分と、GPU プロセスごとの分がそれぞれの色で表示されます。</sub>

</div>

## インストール

```bash
curl -fsSL https://raw.githubusercontent.com/DennySORA/dgxtop/main/install.sh | bash
```

x86_64 または aarch64 の Linux で、glibc 2.34 以降（Ubuntu 22.04、Debian 12、RHEL 9 以降）。DGX Spark も含みます。WSL 2 では Linux 版が動きます。GPU の値には NVIDIA ドライバーが必要で、ない場合も CPU、メモリ、ディスク、ネットワークは表示します。WSL 1、musl、macOS、Windows には対応していません。

インストーラーは CPU に合ったビルドを選び、リリースの `SHA256SUMS` で検証してから `~/.local/bin` にインストールします。以前のバージョンは残り、`./install.sh --rollback` で戻せます。特定のリリースを入れるには、`bash` の後ろに `-s -- --version v2.7.0` を付けます。

Rust 1.100.0（`rust-toolchain.toml` で固定）を使ってソースからビルドすることもできます：

```bash
git clone https://github.com/DennySORA/dgxtop.git
cd dgxtop
cargo build --release --locked
./target/release/dgxtop
```

## 機能

htop は CPU が中心で、nvtop や nvidia-smi は見ている間だけ GPU を表示します。dgxtop は GPU を中心に、どのジョブが GPU メモリをどれだけ使っているかを示し、すべての GPU ジョブとマシン全体を記録します。

- **すべての GPU をひと目で。** 各 GPU の使用率、メモリ、温度、電力、クロック、ファンをライブグラフ付きで表示します。ゲージ、グラフの各列、温度は 100 段階のグラデーションで色が変わります：0% で緑、50% で橙、100% で赤（温度は 0–100°C の尺度）。
- **プロセスごとのメモリ。** GPU メモリを最も多く使う 8 つのプロセスにはそれぞれ色が付き、メモリバー、グラフ、プロセス表で同じ色を使うので、どのジョブがどれだけ使っているかがひと目でわかります。どれほど少なくても、ジョブはメモリバーに少なくとも 1 マス自分の色を持ちます。DGX Spark では、バーの下のグラフで 1 行に満たない列は 1 行の高さで描かれ、ジョブとシステムに比率で分けられるので、両方の色が常に見えます。色はプロセス名から決まるため、ジョブや dgxtop を再起動しても同じ色のままです（表示中の別のプロセスがその色を使っている場合を除きます）。
- **実行内容で名前を付ける。** `python -m vllm.entrypoints.openai.api_server` は `vllm.api_server`、`ComfyUI` フォルダーで実行した `python main.py` は `ComfyUI/main` と表示され、`python3` にはなりません。
- **GPU プロセス。** GPU を使うすべてのプロセスを、GPU、種別（計算またはグラフィックス）、GPU 使用率、GPU メモリ、CPU、RAM とともに表示します。任意の列で並べ替え、GPU や名前で絞り込み、`K`（SIGTERM）または `F9`（SIGKILL）でプロセスを終了できます。dgxtop が先に確認し、`y` でただちにシグナルを送り、終了したプロセスはすぐに一覧から消えます。
- **Process History。** すべての GPU プロセスを、開始から終了までの 1 回の実行として記録します：実行時間、GPU メモリと RAM のピーク、GPU と CPU の使用率、そして終わり方（終了コードでの終了、シグナルによる終了、dgxtop からの終了、おそらく OOM killer、または実行中）。実行を開くと、完全なコマンドライン、作業フォルダー、そして CPU、メモリ、GPU、スレッド、開いているファイル、ディスク、ネットワークのグラフを表示します。不要になった実行は、1 件ずつ、またはまとめて選んで削除できます。5 分以上続いた実行が終わると、どの画面を見ていてもカードが結果を知らせ、`Enter` で開けます。
- **Overview History と GPU History。** 2 つのタブで、どちらもローカル時刻にそろえた 1 分から 24 時間のバーで表示します。すべてのグラフに現在値、平均、最大値があり、電力のグラフには消費電力量が付きます。Overview History はマシン全体です：CPU、メモリとメモリプレッシャー、マシンが報告するすべての温度（CPU、SoC、各 GPU、ドライブ）、電力、ディスク、ネットワーク。GPU History は 1 枚の GPU です：使用率とメモリアクティビティ、メモリ、温度とファン、電力。GPU が複数あるときは表示する GPU を選び、ページのすべてのグラフがその GPU に切り替わります。CPU の電力を読める環境では、マシンの電力は CPU と全 GPU の合計と CPU の電力で、それぞれに消費電力量が付きます。
- **GPU の詳細。** 1 台ずつ表示します：
  - パフォーマンスステート、スロットルの理由とスロットルされた時間、クロック
  - メモリとメモリバス、PCIe リンクと転送量、NVLink-C2C
  - 温度の上限、ファン、電力上限と消費電力量
  - CUDA、ドライバー、NVML、Linux カーネルのバージョン
  - デバイス、PCI とファームウェア、NUMA と CPU アフィニティ、P2P 経路

  GPU が報告しない値は行を作りません。
- **マシン全体。** コアごとの CPU 使用率、CPU 温度と電力、コアの種類ごとの現在と最大の周波数（cpufreq が上限を下げているときはその上限も）。メモリ、スワップとそのスワップイン／アウトの速度、バッファー、キャッシュ。ディスクの空き容量、IOPS、レイテンシー、ドライブ温度。ネットワークの転送量、エラー、ドロップ。プロセスには所有者のログイン名を表示します（ローカルの `/etc/passwd` だけを読みます）。動画をエンコードまたはデコードしているプロセスがある間は、各プロセスが GPU のエンコーダーとデコーダーを使った割合も表示します。CPU の電力を読める環境（powercap、または GB10 の電力センサー）では、ヘッダーに CPU と全 GPU の合計電力を表示します。これはコンセント側の消費電力ではなく、どれか 1 つでも読めないときは表示しません。
- **架空の VRAM ではなく、メモリプレッシャー。** カーネルが報告するメモリ、CPU、I/O のプレッシャー（PSI）を 10 秒、1 分、5 分の値で表示します。そのリソースを待って処理が止まっていた時間の割合です。起動後にカーネルがメモリ不足で終了させたプロセスの数も表示します。プレッシャーは「さっき遅くなったのはメモリのせいか」に答えますが、「あとどれだけ空いているか」には答えません。空きは Memory パネルの `avail` を見てください。RAM を 7 割使っていてもプレッシャーが 0 % のことがあります。概要画面は、平均値のいずれかが 0 より大きい間だけプレッシャーを表示します。`avail` には RAM に占める割合を添え、残りの少なさに応じた色で示します。
- **GPU が減速されたら、そう表示します。** ドライバーが熱、ハードウェア信号、電力上限、電圧上限のために GPU のクロックを抑えると、すべての画面の上部にバナーが出て、どの GPU か、理由を平易な言葉で、現在のクロックとブースト最大クロック、想定内かどうか、何を確認すべきかを示します（`GPU 0 slowed down: power limit 360 W · 2715 of 3090 MHz · normal under load, a limit up to 390 W lifts it`）。GPU の行にも温度の横に `▼` と理由が出ます。バナーは最後に減速を読み取ってから 10 秒間残るので、ちらつきません。把握したら `Esc` で隠せ、新しい理由が現れたときだけ再表示されます。アイドル中の GPU は、ドライバーが一日中どれかの上限を報告していても、減速とは表示しません。
- **DGX Spark のために。** GB10 のユニファイドメモリでは、RAM バーがシステムの分と GPU ジョブごとの分に分かれます。GPU ビューには、GPU が実際には持たない VRAM 容量ではなく、まだ使えるメモリとメモリプレッシャーを表示します。GB10 の CPU クラスター温度（最も熱いクラスターの名前付き）と NVLink-C2C リンクも読み取り、aarch64 ネイティブビルドを提供します。
- **アプリ内の設定。** すべての設定を、選べる値とその効果とともに 1 ページに並べます：テーマ、動き、読み取り間隔、表示するパネル、`K` / `F9` でプロセスを終了できるか。矢印キーかクリックで選ぶと、すぐに反映され、次回の起動のために保存されます。その下に各データソースの状態が並びます。

## 画面

### Overview

各 GPU の使用率とメモリ、型番を示した CPU（Arm ではコアの種類ごと。DGX Spark では `10× Cortex-A725 + 10× Cortex-X925`）、メモリ、最も忙しいディスクとネットワークインターフェース、色分けされた GPU プロセス。`c` で CPU を、センサーとコアごとの 1 マス（バー、使用率、マシンが伝える場合はそのコアの温度とクロック）に展開します。`i` / `n` でディスク I/O とネットワークのパネルを 1 行に折りたたむと、残りの行がプロセスに回ります。`o` ですべて展開します（折りたたんだ行のクリックでも可）。折りたためるパネルはタイトルに自分のキーを表示し、折りたたみは再起動後も保たれます。`z` を押すと、GPU プロセスの表が一時的に Overview 全体に広がり、見渡して操作できます。もう一度 `z`、`Esc`、または別の画面に切り替えると元に戻ります。

<img src="images/screenshots/workstation-overview.png" alt="RTX 5080（使用率 97%）と RTX 3060 を積んだワークステーションでの Overview：ディスクとネットワークの表と、それぞれの色を持つ 4 つの GPU プロセス" width="100%">

### ライブビュー

`0` を押すと、部屋の反対側からでも読めるライブビューが画面全体を覆います。各 GPU の使用率を最大 15 行の大きな数字で示し、メモリ、温度、電力、クロック、メモリを最も多く使うプロセス、直近数分のスカイラインを添えます。数字は次の数字へなめらかに変わり、背景のオーロラは負荷に応じて明るくなります。`0`、`Esc`、または各ビューのキーで戻ります。

### GPU

1 台ずつ、上に固定された 4 本のライブバーと、ドライバーが報告するすべての情報を表示します。GB10 のように電力上限を報告しない GPU では、電力バーの最大値はディスクに保存された履歴の直近 30 日間の最大消費電力です。記録が今日より前に届くまでは、消費電力の数値だけを表示します。`←` / `→`（`h` / `l`）で GPU を切り替え、収まらないセクションは次のページに回ります。ページの上の区切り線に現在のページと操作キーが表示され、`↑` / `↓` でページを切り替えます。

<img src="images/screenshots/dgx-spark-gpu.png" alt="DGX Spark の GB10 の GPU ビュー：状態、クロック、ユニファイドメモリ、PCIe、NVLink-C2C、温度しきい値、電力と消費電力量、CUDA 13.0、ドライバーと Linux カーネル、デバイス、PCI とファームウェア、トポロジ" width="100%">

<img src="images/screenshots/workstation-gpu.png" alt="高負荷の RTX 5080 の GPU ビュー：電力上限で制限された状態、クロック、VRAM と BAR1、PCIe Gen5、ファンとしきい値、電力上限、CUDA 13.4、ドライバー、デバイス、ファームウェア、2 枚目の GPU への経路" width="100%">

<sub>上：ユニファイドメモリと NVLink-C2C を持つ GB10。下：VRAM と PCIe Gen5 の RTX 5080。シリアル番号と UUID は伏せています。</sub>

### Overview History と GPU History

履歴のグラフは 2 つのタブに分かれ、どちらも 1 分から 24 時間のバー（`←` / `→`、または `w` / `W`）で、すべてのグラフに現在値、平均、最大値を表示します。

**Overview History**（`3`）はマシン全体で、どの GPU を見ていても同じです：CPU、メモリ、マシンが報告するすべての温度（各 CPU パッケージ、SoC、各 GPU、ドライブ）、電力（読める環境では合計と CPU、そうでなければ各 GPU）、ディスク、ネットワーク。

**GPU History**（`4`）は 1 枚の GPU です：使用率（その下にメモリが読み書きされていた時間の割合）、メモリ、温度（その下にファンの回転数）、電力。GPU が複数あるときは `↑` / `↓` または名前のクリックで GPU を選び、ページのすべてのグラフがその GPU のものになります。一度も回らなかったファンや、ゼロのままのメモリアクティビティは空のグラフにしません。ここで選んだ GPU と GPU ビューの GPU は同じです。

タブのグラフが収まらないときは、バーサイズの行の下の区切り線に上下に残るパネルの数が表示され、`PgUp` / `PgDn` でスクロールします。Overview History では `↑` / `↓` でもスクロールできます。注目するグラフを大きくするには、各パネルのタイトルに表示されたキーでほかのパネルをタイトル行に折りたたみます（ページの先頭にまとまります）：Overview History は `c` CPU、`m` メモリ、`t` 温度、`p` 電力、`i` ディスク、`n` ネットワーク、GPU History は `u` 使用率、`v` メモリ、`t` 温度、`p` 電力。`o` でそのタブのパネルをすべて展開し、折りたたみは再起動後も保たれます。`s` はメモリパネルの 2 本のプレッシャーのグラフ（`some` と `full`）を隠し、使用中の RAM だけを残します。もう一度 `s` を押すか `o` を押すと戻ります。

<img src="images/screenshots/workstation-overview-history.png" alt="2 GPU ワークステーションの 1 分バーの Overview History：CPU、メモリ、GPU 使用率、GPU メモリ、GPU 温度、消費電力量付きの GPU 電力、ディスク、ネットワーク、各 GPU の平均とピークの表" width="100%">

### Process History

すべての GPU プロセスを実行ごとに表示します。実行中のものが常に一番上、その後は新しい順です：いつ始まり、どれだけ動き、GPU メモリと RAM のピークはいくつで、どう終わったか。`Enter` で実行を開くと、上にその情報（開始・終了時刻、実行時間、親プロセス、作業フォルダー、プログラム、cgroup、コマンドライン。`e` で全体を表示、`y` でコピー）が固定され、その下にグラフを表示します。GPU パネルはタイトルに各 GPU の型番（例：`GPU 0 · RTX 5080`）を示し、その実行が使った GPU ごとに分けて表示します：その GPU での使用率（`util 0`。GB10 のようにドライバーがプロセスごとの使用率を出さない GPU では、その GPU 全体の使用率 `dev 0`）と、その GPU で使ったメモリ（`mem 0`）。4 枚を超える分は合計（`util Σ`、`mem Σ`）に含まれます。`dev` はその GPU 上の全プロセスの合計なので、2 つのジョブが同時に GPU を使うと、どちらの実行にも合計の負荷が表示されます。どの実行が同時に動いていたかは、一覧の開始時刻と実行時間で確認できます。グラフが読める高さで 1 ページに収まらないときはページに分かれ、区切り線に現在のページが表示され、`↑` / `↓` でめくります。`/` で実行を名前か PID で絞り込みます。`g` / `G` で一覧の先頭／末尾へ移動します。`Space` で実行に印を付け、`a` で終了済みの実行すべてに印を付け、`d` で確認のうえ印を付けた実行（印がなければ選択中の実行）を削除します。実行中のものは残ります。

<img src="images/screenshots/workstation-process-history.png" alt="GPU プロセスの実行を並べた Process History：開始時刻、PID、名前、GPU、実行時間、GPU メモリと RAM のピーク、GPU と CPU の使用率、実行中か終了かの状態" width="100%">

<img src="images/screenshots/workstation-process-run.png" alt="開いた実行：PID、名前、GPU、開始、終了、実行時間、ユーザー、そして CPU、メモリ、GPU 使用率、GPU メモリ、スレッドと開いているファイル、ディスク、ネットワークのグラフ" width="100%">

<sub>この実行のフォルダー、プログラム、cgroup、コマンドラインは伏せています。</sub>

## 特長

- **1 台のマシンに複数の GPU。** DGX Spark（GB10）と、RTX 5080 と RTX 3060 を積んだワークステーションでテスト済みです。各 GPU は番号の横に型番が付き（`GPU 0 · RTX 5080`）、固有の色を持ちます。色はどの画面でも同じです。番号はドライバーのもので、`nvidia-smi` の表示と同じです。CUDA は `CUDA_DEVICE_ORDER=PCI_BUS_ID` を設定しない限り最も速い GPU を先に数えるため、ジョブの `cuda:0` が `GPU 0` とは別のカードのことがあります。
- **長く残る履歴。** 履歴はディスクに保存され、再起動しても残り、保存期限はありません。バーの大きさごとに最新の 300 本を残すので、1 分バーは直近 5 時間、24 時間バーは約 10 か月をカバーします。Process History は最新の 512 回の実行を表示します。記録するのは dgxtop の実行中です。
- **軽量。** Rust 製です。読み取りは既定で毎秒 1 回（`+` / `-` で変更、最短 0.1 秒）、GPU の遅い値は見ている間だけ読み、変わった部分だけを描き直します。GPU 2 枚のワークステーションで CPU コア 1 つの約 1 % です。動きは最大で毎秒 60 フレームで描きます。
- **どの端末サイズでも。** ワイド、1 カラム、コンパクトのレイアウトで、40×10 まで対応します。キーボードとマウス、4 つの配色テーマに対応しています。
- **プライバシー。** ネットワークアクセスもテレメトリーもありません。設定と履歴は本人だけが読めるファイルです。Process History は GPU プロセスのコマンドライン、作業フォルダー、プログラムを保存しますが、環境変数は保存しません。
- **安全なプロセス操作。** 操作できるのは自分のプロセスだけで（`sudo` で起動した場合は `sudo` を実行したユーザーのプロセス。root で直接ログインした場合は操作できません）、確認の後にだけ実行します。シグナルは pidfd 経由で、画面で選択していたそのプロセスに送るので、再利用された PID に届くことはありません。`--read-only` で無効にできます。
- **安全な更新。** インストーラーはダウンロードしたファイルをすべて検証し、以前のバージョンを残すので、1 コマンドで戻せます。

## アーキテクチャ

dgxtop は 1 つのプログラムです。各 Adapter が自分のスレッドでハードウェアの担当部分を読み、読み取った値はデータ経路を流れ、Manager が画面に描く表示用データにまとめます。

```mermaid
flowchart LR
    kernel["Linux カーネル<br/>NVIDIA ドライバー"] --> adapters["Adapters<br/>それぞれ 1 スレッド"]
    adapters --> collectors[Collectors]
    collectors --> state["State<br/>メモリ上のみ"]
    state --> history[History]
    history --> compression["Compression<br/>1 分から 24 時間のバー"]
    history --> store[("Store<br/>SQLite とファイル")]
    state --> manager[Manager]
    history --> manager
    manager --> viewer["Viewer<br/>Ratatui"]
    viewer -. キーとマウス .-> manager
    manager -. 確認済みの K または F9 .-> actions["プロセス操作<br/>pidfd"]
```

| 構成要素 | 役割 |
|---|---|
| Adapters | ハードウェアを読みます：`/proc`、hwmon、thermal zone、powercap、GPU の NVML、ネットワーク、ファイルシステム。それぞれ専用のスレッドで動きます。ドライバーや応答しないマウントで止まることがあるため、NVML とファイルシステムは子プロセスで読みます。読み取り専用のプローブが各 GPU プロセスを追跡します。 |
| Collectors | 読み取り値から導かれる値を求めます：カウンターからのレート、複数のセンサーからの 1 つの値、プロセスごとに 1 行。 |
| State | ライブスナップショットと短期のトレンドをメモリ上にだけ保持し、値ごとに最適な出所を選びます。 |
| History | Overview History と Process History を保持し、何を残し何を手放すかを決めます。 |
| Compression | サンプルを、ローカル時刻にそろえた 1 分から 24 時間のバーにまとめます。 |
| Store | SQLite データベースとファイルを、頼まれたとおりにだけ読み書きします。 |
| Manager | 1 つのスレッドで、何を読むかを決め、届いた値を受け取り、設定を適用し、頼まれた操作を引き渡し、表示用データを作ります。 |
| Viewer | Manager の表示用データから Ratatui で画面を描き、キーやマウス操作をコマンドに変換します。 |
| Runtime | 各 adapter のスレッドを動かし、止まったり落ちたりした子プロセスを新しいものに替えます。端末、シグナル、ログも管理します。 |

プロジェクトページの[技術解説](https://dennysora.me/ja/projects/tools/dgxtop/#architecture)では、1 つのサンプルをカーネルから画面まで追い、adapter プロセス、出所の選択、階層化された履歴、Process History、GPU メモリの色分け、安全なプロセス操作、上限と過負荷、ディスク上のファイルを、図とともに説明しています。

<details>
<summary>コードの構成</summary>

コードは、共通の契約 crate を中心にした 11 個の crate からなる Rust workspace です。

| Crate | 内容 |
|---|---|
| `dgxtop` | プログラム本体：コマンドライン、モード、起動、組み立て |
| `dgxtop-core` | 共通の型：指標、コマンド、表示用データ、構成要素間のインターフェース |
| `dgxtop-runtime` | adapter のスレッドと子プロセス、端末、シグナル、ログ、時計 |
| `dgxtop-adapters` | procfs、hwmon、thermal、powercap、NVML、ネットワーク、ファイルシステム、プロセスのプローブとプロセス操作 |
| `dgxtop-collectors` | 読み取り値から導かれる値：レート、合計、プロセス表 |
| `dgxtop-state` | ライブスナップショット、値ごとの最適な出所、短期のトレンド |
| `dgxtop-history` | Overview History、Process History と、それぞれが残すもの |
| `dgxtop-compression` | 1 分から 24 時間のバー |
| `dgxtop-store` | SQLite データベースとファイル |
| `dgxtop-manager` | すべてをまとめる 1 つのスレッド：スケジュール、設定、コマンド、表示用データ |
| `dgxtop-ui` | 画面、ウィジェット、キーマップ |

</details>

## 使い方

```bash
dgxtop                       # ライブモニター
dgxtop -i 0.5                # この実行だけ 0.5 秒ごとにサンプリング（保存済み設定は変更しない）
dgxtop -t amber              # この実行の配色テーマ：dark、cyan、green、amber
dgxtop --no-gpu              # GPU を読まない
dgxtop --read-only           # プロセス操作を無効化
sudo -H dgxtop --any-user    # K／F9 で全ユーザーのプロセスを終了（root で動かす htop と同様）
dgxtop --replay demo.json    # 記録を再生：シミュレーションデータ、読み取り専用、何も残さない
dgxtop --check-config        # すべての設定と、ファイル内の合わない値を表示
dgxtop --diagnostics-json    # バージョン、ファイルの場所、各ソースがこのマシンで見つけたものと欠けているものを JSON で出力
dgxtop --snapshot-json       # 現在のすべての指標と GPU プロセスを JSON で出力して終了
dgxtop --snapshot-json --redact   # 同じ内容を共有できる形で：ホスト、ハードウェア、ユーザーの名前を含みません
dgxtop --version --verbose   # バージョン、commit、ツールチェーン、ターゲット、SQLite ランタイム
```

**スクリプト向けのスナップショット：** `--snapshot-json` は、レートに値が付くよう 3 分の 1 秒ほどの間にすべてを 2 回読み取り、標準出力に JSON を 1 つ出力して終了します。ファイルは一切書かず、実行中の dgxtop と並行して動かせ、プロセスには何も操作しません。値のない指標は 0 ではなく `null` と理由を出力し、コマンドラインは出力しません。例：`dgxtop --snapshot-json | jq '.processes'`。

スナップショットには、ホスト名、GPU の UUID、マウントポイント、ネットワークインターフェース、各 GPU プロセスの名前と所有者のログイン名が含まれます。issue やチャットに貼り付けるときは `--redact` を付けてください。ホストの名前と id、GPU の UUID とシリアル番号、マウントポイントなどのパス、インターフェース名、プロセス名とログイン名が取り除かれ、数値はすべて残ります。GPU は名前が出てくるすべての箇所で `GPU-redacted-0` になるため、各指標と各プロセスは自分の GPU を指したままです。ドキュメントには `"redacted": true` と記されます。

**CPU 電力と合計電力：** root 権限が必要な CPU 電力データを読むには、`sudo` で dgxtop を起動してください。Linux の powercap/RAPL エネルギーカウンターは通常 root だけが読み取れます。権限がない場合、GPU 電力が取得できても、CPU 電力と CPU＋GPU の合計電力は表示されません。

```bash
sudo -H "$HOME/.local/bin/dgxtop"  # 上記のインストーラーでインストールした場合
sudo -H ./target/release/dgxtop   # ソースからビルドした場合。リポジトリー内で実行
```

ハードウェアとドライバーが CPU 電力データを提供し、すべての GPU が電力を報告できる場合に合計を表示します。`sudo` でも存在しないセンサーの値は取得できません。デフォルトのパスでは、上記のコマンドは root の設定と履歴を使います。プロセスの終了操作（`K`／`F9`）は `sudo` を実行したユーザーとして動作し、そのユーザーのプロセスだけを終了でき、root や他のユーザーのプロセスには届きません。`sudo` を経由しない root セッションではプロセスを終了できません。`--any-user` を付けると、その実行に限りこの制限を外せます（root で動かす `htop` と同様）。`K`／`F9` は OS が root に許すすべてのプロセス（root や他のユーザー、コンテナー内のプロセスを含む）に届き、PID 1 と dgxtop 自身のプロセスは保護されたままで、ヘッダーに `ANY-USER` と表示されます。

`--config` と `--state-dir` には、設定ファイルと状態ディレクトリーの絶対パスを指定します。コマンドライン引数は、その実行に限って保存済み設定を上書きします。

各パネルはタイトルの右側に自分のキーを表示し、ページのある画面ではページの上の区切り線にページ送りのキーを表示します。フッターには全体のキーだけを残します。矢印キーのないキーボードでは、`h` / `j` / `k` / `l` が `←` / `↓` / `↑` / `→` の、`Ctrl-U` / `Ctrl-D` が `PgUp` / `PgDn` の、`<` / `>` が `Home` / `End` の代わりになります。

| キー | 動作 |
|---|---|
| `1`–`6`、`Tab`、`Shift-Tab` | Overview、GPU、Overview History、GPU History、Process History、Settings（`F2` でも） |
| `0` | ライブビュー：各 GPU を大きな数字で表示し、離れた場所からでも読めます（`0`、`Esc`、または各ビューのキーで戻る） |
| `q`、`Ctrl-C` | 終了（フィルター入力中の `q` は文字入力、`Ctrl-C` は常に終了） |
| `+` / `-` | サンプリングを速く／遅く |
| `j`/`k`、矢印、`PgUp`/`PgDn`（`Ctrl-U`/`Ctrl-D`）、`Home`/`End`（`<`/`>`） | Overview と Settings で選択を移動 |
| `c` | CPU センサーとコアごとのバーの表示切替（CPU パネルのクリックでも可） |
| `i` / `n`、`o` | Overview のディスク I/O／ネットワークのパネルを 1 行に折りたたむ、またはすべて展開（再起動後も保持） |
| `[` / `]` | メモリパネルの GPU プロセスをスクロール |
| `z` | GPU プロセスの表を一時的に Overview 全体に表示、または元に戻す（`Esc` でも可） |
| `s` / `r` | 次のソート列／逆順 |
| `g` | GPU フィルターを切替（全 GPU → 各 GPU） |
| `/` | プロセスや Process History の実行を名前か PID でフィルター（`Enter` で適用、`Esc` でクリア；`Ctrl-B`/`Ctrl-F`/`Ctrl-A`/`Ctrl-E` でカーソル移動） |
| `K` / `F9` | 選択したプロセスを SIGTERM／SIGKILL で終了（確認あり） |
| `y`/`Enter`、`n`/`Esc` | 確認に答える：実行する／しない |
| `h`/`l`、`←`/`→` | GPU ビューで前／次の GPU；履歴ビューで前／次のバーの大きさ（`W` / `w` も可） |
| `k`/`j`、`↑`/`↓` | GPU ビューと開いた実行のグラフで前／次のページ；Process History の一覧で前／次の実行；GPU History で前／次の GPU；Overview History のグラフが収まらないときにスクロール |
| `PgUp`/`PgDn`、`Ctrl-U`/`Ctrl-D` | GPU ビューと開いた実行のグラフで前／次のページ；Overview History または GPU History のグラフが収まらないときにスクロール |
| `g`/`Home`/`<`、`G`/`End`/`>` | Process History の一覧の先頭／末尾；開いた実行と GPU ビューの最初／最後のページ；Overview History と GPU History の最初／最後のグラフ |
| `c`/`m`/`t`/`p`/`i`/`n`、`o` | Overview History のパネル（CPU、メモリ、温度、電力、ディスク、ネットワーク）をタイトル行に折りたたむ、またはすべて展開（再起動後も保持） |
| `u`/`v`/`t`/`p`、`o` | GPU History のパネル（使用率、メモリ、温度、電力）をタイトル行に折りたたむ、またはすべて展開（再起動後も保持） |
| `s` | Overview History のメモリパネルのプレッシャーのグラフ（`some`、`full`）を隠す／表示する（再起動後も保持） |
| `Enter` | Process History で選択した実行を開く／閉じる |
| `e` / `y` | 開いた実行のコマンドライン全体を表示／コピー（OSC 52） |
| `Space` | Process History で選択した実行に印を付ける／外す |
| `h`/`l`、`←`/`→`、`Space` | Settings で、選択した設定の前／次の値；`Space` は順に切り替え |
| `a` | Process History で終了済みの実行すべてに印を付ける、またはすべて外す（`Esc` で印をクリア） |
| `d`、`Delete` | 印を付けた実行（なければ選択中の実行）を Process History から削除（確認あり。実行中のものは残る） |

## 設定とファイル

| 用途 | 場所 |
|---|---|
| 設定と折りたたんだパネル | `$XDG_CONFIG_HOME/dgxtop/v2/config.json`（`~/.config/dgxtop/v2/config.json`） |
| Overview History：すべてのバー（最大 64 MiB） | `$XDG_STATE_HOME/dgxtop/v2/history_tiers.sqlite3`（`~/.local/state/...`） |
| Process History（最大 64 MiB） | `$XDG_STATE_HOME/dgxtop/v2/process_history.sqlite3` |
| ログとインスタンスロック | `$XDG_STATE_HOME/dgxtop/v2/dgxtop.log`、`instance.lock` |

ディレクトリは `0700`、ファイルは `0600` で作成します。履歴がいっぱいになると、古いデータから手放します。Process History では、最も長く見ていない終了済みの実行からです。dgxtop がこれらのファイルを削除することはありません。壊れているか形式が異なり使えないデータベースは `<名前>.unusable` に改名し（最新の 1 つだけ残します）、新しく作り直します。`history.sqlite3` と `process_recent.json` は 2.7 までの直近の分のデータで、一度だけバーに取り込み、その後は名前の末尾に `.before-3` が付きます。`audit.sqlite3` は 2.7.0 までのプロセス操作の記録で、今は使わず、そのまま残します。

`config.json` にはデフォルトと異なる項目だけを書けば十分です。`dgxtop --check-config` がすべての設定を一覧します。dgxtop が知らない名前は読み飛ばし、合わない値は、代わりに使うデフォルトとともに知らせます。以前のバージョンで保存した設定は引き続き有効で、そのファイルは最初の変更を保存するときに `config.json.before-3` として、読めないファイルは `config.json.unusable` として残します。dgxtop v1 の設定ファイル `~/.config/dgxtop/config.json` は読み込まず、変更もしません。

## ライセンス

Apache-2.0。[LICENSE](../LICENSE) を参照してください。
