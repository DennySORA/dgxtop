<div align="center">

# dgxtop

**GPU が今していること、昨夜していたこと、マシンが突然落ちた理由がわかる。**

Linux の端末で動く NVIDIA GPU モニター。DGX Spark のために作り、普通のワークステーションでも使えます。

[English](../README.md) · [繁體中文](README.zh-TW.md) · [プロジェクトページ](https://dennysora.me/en/projects/tools/dgxtop/) · [リリース](https://github.com/DennySORA/dgxtop/releases)

<img src="images/tour.gif" alt="GPU 2 基のワークステーションでの dgxtop：大きな数字のライブ画面、概要、GPU、2 つの履歴、プロセス履歴と開いたレンダリング、システム画面" width="100%">

<sub>ふだんの仕事をしている GPU 2 基のワークステーションで、dgxtop を 30 秒で一巡り。</sub>

</div>

多くのモニターは今だけを見せて、忘れます。dgxtop は各 GPU の毎秒の状態、GPU ジョブの始まりから終わり、そして異常が起きる前後の数時間を**覚えています**。

- **GPU メモリを使っているのは誰？** ジョブごとに色があり、バーでもグラフでも一覧でも同じです。
- **昨夜の学習はどうなった？** その実行を開けば、かかった時間、終わり方、毎秒のグラフがわかります。
- **このマシンで何が起きた？** dgxtop はシステムのログからエラーを自動で集めて分類し、意味をわかる言葉で伝えます。
- **マシンはなぜ落ちた？** dgxtop はフライトレコーダーのように記録し、疑わしい部品を挙げます。
- **重くない？** 忙しい GPU 2 基で、CPU コア 1 つの約 3 %、メモリ 75 MB ほどです。

**3.0 の新機能：** なめらかに動く新しい画面、ライブ画面、毎秒の履歴、自動で集まるエラーログ、クラッシュの記録、GPU の並列比較、電圧・メモリモジュール・ファン、静かな通知、軽く作り直したエンジン。[すべての変更（英語）](releases/v3.0.0.md)

## インストール

**Ubuntu、Debian、DGX OS**（以後は `apt` で更新）：

```bash
sudo curl -fsSL https://dennysora.github.io/dgxtop/dgxtop-archive-keyring.gpg -o /etc/apt/keyrings/dgxtop-archive-keyring.gpg
sudo curl -fsSL https://dennysora.github.io/dgxtop/dgxtop.sources -o /etc/apt/sources.list.d/dgxtop.sources
sudo apt update && sudo apt install dgxtop
```

**Fedora、RHEL、Rocky、AlmaLinux**（`yum` でも同じ）：

```bash
sudo curl -fsSL https://dennysora.github.io/dgxtop/dgxtop.repo -o /etc/yum.repos.d/dgxtop.repo
sudo dnf install dgxtop
```

**openSUSE：**

```bash
sudo zypper addrepo https://dennysora.github.io/dgxtop/dgxtop.repo
sudo zypper install dgxtop
```

**その他の Linux**（root 不要）：

```bash
curl -fsSL https://raw.githubusercontent.com/DennySORA/dgxtop/main/install.sh | bash
```

あとは `dgxtop` と入力するだけです。

glibc 2.34 以降の x86_64 と aarch64 で動きます：Ubuntu 22.04、Debian 12、RHEL 9 以降と WSL 2。GPU の値には NVIDIA ドライバーが必要です。なくても CPU、メモリ、ディスク、ネットワークは表示します。インストーラーはダウンロードを検証し、前の版を残します。`./install.sh --rollback` で戻せ、`bash -s -- --version v3.0.0` で版を選べます。インストーラーからパッケージに替えるときは `~/.local/bin/dgxtop` を削除してください。残すと古いほうが起動することがあります。

<details>
<summary>パッケージが本物かどうかの確かめ方</summary>

これは作者自身のリポジトリで、ディストリビューション公式のものではありません。中身は[リリース](https://github.com/DennySORA/dgxtop/releases)と同じバイナリで、GitHub Actions がこのソースからビルドします。すべて 1 つの鍵で署名され、署名のないものはパッケージマネージャーが拒否します。鍵のフィンガープリントは

`22ED 169B 416D 4E46 7B17  CEEE 320C F4AC 75B8 4A1D`

配布されている鍵は次のコマンドで確認できます：

```bash
curl -fsSL https://dennysora.github.io/dgxtop/rpm/dgxtop.asc | gpg --show-keys --fingerprint
```
</details>

<details>
<summary>自分でビルドする</summary>

```bash
git clone https://github.com/DennySORA/dgxtop.git
cd dgxtop
cargo build --release --locked
./target/release/dgxtop
```

Rust 1.100.0 を `rust-toolchain.toml` で固定しています。
</details>

## 最初の 1 分

| キー | 表示されるもの |
|---|---|
| `1` … `7` | 左から順に 7 つの画面 |
| `0` | 部屋の反対側からも読めるライブ画面 |
| `Enter` | 選んだものの詳細 |
| `Esc` | 戻る |
| `q` | 終了 |

残りは覚えなくても大丈夫です。どのパネルも右上に自分のキーを示しています。マウスでも、タブ、行、グラフの時点をクリックできます。

## できること

### すべてを一目で · `1`

<img src="images/overview.png" alt="ワークステーションの概要：CPU とメモリ、99 % の RTX 5080 と RTX 3060、ディスク、ネットワーク、色分けした GPU プロセス" width="100%">

GPU ごとの負荷、メモリ、温度、電力、クロック、ファン。その下にディスク、ネットワーク、GPU を使うすべてのプロセス。名前は見慣れた形で表示します。`python -m vllm.entrypoints.openai.api_server` は `python3` ではなく `vllm.api_server` です。

- `s` で並べ替え、`/` で名前か PID を検索、`g` で 1 基の GPU だけ、`z` でプロセスを全画面に。
- `K` で終了、`F9` で強制終了。必ず先に確認します。`--read-only` でどちらも無効にできます。
- `c` で CPU の全コアを表示します。

### 離れた場所から読む · `0`

<img src="images/live.gif" alt="2 基の GPU のライブ画面：光る大きな 99 % と 0 %、オーロラを背にした直近数分のスカイライン" width="100%">

大きな数字、最もメモリを使うジョブ、スカイラインになった直近の数分間。負荷が高いほどオーロラが明るくなります。

### 過去に戻る · `3` と `4`

<img src="images/gpu-history.png" alt="GPU History の GPU Overview：2 基の GPU の使用率、メモリ、温度、電力を並べて表示" width="100%">

1 本のバーは 1 秒から 1 日まで。`←` / `→` で変え、`[` / `]` で前後に移動、グラフをクリックすると拡大、`Esc` で今に戻ります。`4` は GPU を並べて、または 1 基ずつ。`3` はマシン全体：CPU、メモリ、すべての温度、電力と電力量、ディスク、ネットワーク。

<img src="images/overview-history.png" alt="ワークステーションの全体履歴：1 時間あまりの CPU、メモリ、4 つの温度、合計と CPU の電力、ディスク、ネットワーク" width="100%">

毎秒の記録は約 1 週間、毎分は数か月、15 分ごとは数年残ります。これらの履歴は最大約 40 MB の 1 ファイルに収まり、フライトレコーダーは別のファイルに保存されます。記録するのは dgxtop の実行中だけです。

### ジョブの終わり方を調べる · `6`

<img src="images/run.png" alt="開いたレンダリングの実行：開始時刻、コマンド、CPU、メモリ、GPU、電力、温度、スレッド、ファイル、ディスク、ネットワークのグラフ" width="100%">

GPU を使ったプロセスはすべてここに残ります。いつ始まり、どれだけかかり、メモリの最大値はいくつで、どう終わったか：正常終了、エラーコード、シグナル、メモリ不足、GPU のエラー、マシンの再起動。`Enter` で開くとコマンドとグラフが出ます。`e` でコマンド全体、`y` でコピー、`Space` で印、`d` で削除します。

### エラーログを自動で集める · `5`

<img src="images/errors.png" alt="ワークステーションの Serious ページ：7 回の突然の停止と 1 件のドライブエラーと日付、下に選んだものの疑わしい部品と手がかり" width="100%">

<sub>あるワークステーションの実際の記録で、システムのログから見つけたものです。下に続くログの原文は切り取りました。</sub>

もう自分で `journalctl` や `dmesg` を探す必要はありません。dgxtop がシステムのログを読み、大事なものを選び、ページ（`h` / `l`）に分けて残します。システムが自分のログを捨てた後でも、ここに残ります。

| ページ | 集めるもの | 保存 |
|---|---|---|
| `Power & crashes` | 突然の停止、カーネルのクラッシュ、停止したままの状態 | 無期限 |
| | 通常の再起動 | 365 日 |
| `Hardware` | CPU、メモリ、ドライブ、ファイルシステムのエラー、範囲外の電圧 | 無期限 |
| | 訂正された PCIe エラー、CPU の過熱 | 90 日 |
| `GPU` | GPU 自体の故障 | 無期限 |
| | GPU 上のプログラムのエラー、熱や電源による GPU の減速 | 90 日 |
| `Programs` | メモリ不足 | 無期限 |
| | プログラムのクラッシュ、サービスの失敗 | 30 日 |
| | カーネルのその他のエラー | 7 日 |

`Serious` には無期限に残すものがすべて集まります。1 時間以内の同じエラーは 1 行にまとめ、回数を示します。`Enter` で開くと、意味、始まりと終わり、ログの原文が出ます。

dgxtop を閉じていた間のことも、入れる前のことも、システムのログが残っている限り見つけます。このログを読めるのは root と、`adm`・`systemd-journal` グループだけです。

**異常の記録を書き出す。** `y` で 1 件のイベントを説明付きの JSON としてコピーし、`dgxtop --events-json` ですべてのイベントを一覧表示します。同じ保存先を指定し、`dgxtop --incident-json NUMBER` の `NUMBER` に異常の `number` を入れると、イベントとその前後の全測定値、記録が途切れた回数を出力できます。

### 異常の前後を振り返る · `5` の後に `t`

**System → Machine** で `t` を押すと、直近 **24 時間**のタイムラインが開きます。一覧で異常を選んで `t` を押すと、**発生前後の各 6 時間**を確認できます。複数回の異常を 1 行にまとめた場合は、最初の発生の 6 時間前から最後の発生の 6 時間後まで残ります。突然停止した場合は次の起動から 6 時間後まで残り、通常の再起動だけなら追加の保存はありません。

次回の起動時に dgxtop はシステムログを確認し、残っている測定値を確保して記録を再開します。マシンや dgxtop が停止していた時間は空白のままです。複数のイベントで重なる時間帯の測定値は一度だけ保存し、関連するイベントが一つでも残っている間は保持します。

「`a`」で記録のある時間帯をグラフの幅に合わせます。1 時間以内に拡大すると個々の測定値を確認できます。ディスクの読み書き、IOPS、キューの深さ、待ち時間を、マシン全体の CPU・メモリ・I/O の負荷と比較できます。

**Events file** はデータベースのサイズです。**Recent samples** は直近の記録ペースから見積もった 1 日分の測定データ量で、索引やトランザクションログを含みません。ディスクへの実際の書き込み量はこれを上回ることがあります。

### マシンが落ちた理由を調べる · `5`

<img src="images/sudden-stop.png" alt="開いた突然の停止：疑いは電源ユニット、次に商用電源かマザーボード。7 つの手がかりと、直前 3 分半の電力、負荷、電圧、温度" width="100%">

<sub>これは予行です。値はこのワークステーションの実測値で、電源断は模擬です。</sub>

dgxtop は電力のピーク、電圧、温度などを通常は 10 秒ごと、高負荷時は 2 秒ごとに記録します。負荷の高いプログラムを含む詳細な記録は通常は 1 分ごと、高負荷時は 10 秒ごとです。突然の停止を `Enter` で開くと、直前の最大 5 分間の概要と、電源ユニット、商用電源、マザーボード、CPU、メモリ、GPU、ドライブ、冷却、ソフトウェアのうち**疑わしいもの**とその理由がわかります。`t` でタイムライン全体を開けます。

> 疑わしい部品は手がかりで、証明ではありません。約 20 ミリ秒より短い変動や、読み取りの合間の電圧低下は見えません。

### ハードウェアを知る · `2` と `5`

<img src="images/gpu.png" alt="RTX 5080 の GPU 画面：状態、エンジン、シェーダーの活動、クロック、メモリ、PCIe、温度の上限、電力、CUDA、ドライバー、ファームウェア" width="100%">

`2` は GPU が伝えるすべて：クロックが抑えられた理由と時間、シェーダーの仕事、PCIe、各種の上限、ファン、CUDA、ドライバー、ファームウェア。

<img src="images/system.png" alt="System 画面：RAM の内訳、9 つの温度、ファン、7 つの電圧、カーネル、ドライブ、ネットワーク、マシン" width="100%">

`5` はマシンの残り：RAM を使っているもの、すべての温度・ファン・電圧、ドライブ、接続。ハードウェアが伝えない値は、空の行になりません。

### 大事なときだけ知らせる

画面の下の静かな 1 行だけ。ポップアップも音もありません。

- 熱や電源で GPU が遅くなった、またはドライバーが GPU のエラーを報告した（わかる言葉で）
- 長いジョブが止まったまま GPU メモリを持っている
- このままだと RAM、GPU メモリ、ディスクが数時間で満杯になる
- 長い実行が失敗した、またはマシンが突然止まっていた

`Esc` で隠し、`f` でその実行を開きます。

## DGX Spark のために

<img src="images/dgx-spark.png" alt="DGX Spark の概要：システムと 3 つの GPU ジョブに分けた統合メモリ、96 % の GB10" width="100%">

DGX Spark では CPU と GPU が 1 つのメモリを共有するので、「VRAM」だけを見ると誤解します。dgxtop はそれをシステムと GPU ジョブごとに分け、残りを示します。GB10 のコアクラスター、2 つのファン、NVLink-C2C、DGX のリリースも読み、ネイティブの aarch64 版があります。

## すべてのキー

<details>
<summary>表を開く</summary>

| キー | 働き |
|---|---|
| **どこでも** | |
| `1`–`7`、`Tab`、`Shift-Tab` | 概要、GPU、全体履歴、GPU 履歴、システム、プロセス履歴、設定（`F2` も） |
| `0` | ライブ画面 |
| `+` / `-` | 読み取りを頻繁に／少なく。毎秒 10 回から毎分 1 回まで |
| `f`、`Esc` | 下の通知が指すものを開く；隠す |
| `q`、`Ctrl-C` | 終了 |
| `h` `j` `k` `l` | 矢印キーの代わり |
| **概要** | |
| `↑` / `↓`、`Enter` | プロセスを選ぶ；その実行を開く |
| `s` / `r` | 次の列で並べ替え；逆順 |
| `g`、`/` | 1 基の GPU だけ；名前か PID で検索 |
| `K` / `F9` | 終了（SIGTERM）／強制終了（SIGKILL）。先に確認 |
| `c`、`i`、`n`、`o` | CPU コア；ディスク／ネットワークを畳む；すべて開く |
| `z` | プロセスを全画面に |
| **GPU** | |
| `←` / `→`、`↑` / `↓` | 別の GPU；別のページ |
| **全体履歴、GPU 履歴** | |
| `←` / `→` | バーの時間を短く／長く |
| `[` / `]`、クリック、`Esc` | 前／後へ；拡大；今に戻る |
| `↑` / `↓` | GPU 履歴で：すべての GPU、または 1 基 |
| `c` `m` `t` `p` `i` `n` / `u` `v` `t` `p`、`o` | パネルを畳む；すべて開く |
| `s` | 全体履歴で：メモリの圧迫 |
| **システム** | |
| `←` / `→` | マシン、重大、電源とクラッシュ、ハードウェア、GPU、プログラム、タイムライン |
| `↑` / `↓`、`Enter`、`y` | イベントを選ぶ；開く；人や AI のためにコピー |
| `t` | Machine からは直近 24 時間、異常を選んでいれば前後各 6 時間を表示 |
| **タイムライン** | |
| `a` | 記録のある時間帯をグラフの幅に合わせる |
| `z` / `Z`、グラフをクリック | 拡大・縮小、またはクリックした位置を拡大 |
| `[` / `]`、`,` / `.` | 表示範囲を前後に移動、カーソルを移動 |
| `Enter`、`r`、`Esc` | 測定値の確認、表示範囲のリセット、戻る |
| **プロセス履歴** | |
| `↑` / `↓`、`g` / `G`、`/` | 選ぶ；最初／最後；検索 |
| `Enter`、`e`、`y` | 実行を開く；コマンド全体；コピー |
| `Space`、`a`、`d` | 印；終わったものすべてに印；削除（先に確認） |
| **設定** | |
| `↑` / `↓`、`←` / `→` | 設定を選ぶ；変える。すぐに反映され、保存されます |

</details>

## コマンドライン

```bash
dgxtop -i 0.5                    # 今回は毎秒 2 回読む
dgxtop -t amber                  # 色：dark、cyan、green、amber
dgxtop --read-only               # プロセスを終了できなくする
dgxtop --events-json             # このマシンに起きた問題を、人や AI のために
dgxtop --incident-json NUMBER    # --events-json のイベント番号で異常の前後の全測定値を出力
dgxtop --snapshot-json           # すべての値を 1 回、スクリプト用に
dgxtop --snapshot-json --redact  # 名前と識別子を除き、共有できる形で
dgxtop --help                    # そのほか
```

**root で動かすと、もっと見えます。** 多くの CPU の電力と、ドライブの電源喪失回数（`nvme-cli` か `smartmontools` も必要）は、Linux では root しか読めません：`sudo -H dgxtop`、インストーラーで入れた場合は `sudo -H ~/.local/bin/dgxtop`。`K` と `F9` が届くのは、`--any-user` を付けない限り自分のプロセスだけです。

## よくある質問

- **何か送信しますか？** いいえ。ネットワークもテレメトリーも使いません。ファイルは手元のマシンにあり、読めるのはあなただけです。GPU プロセスのコマンドラインとシステムのログを含むので、`--events-json` や `--incident-json` の出力は共有前に確認してください。
- **どのマシンで試しましたか？** DGX Spark（GB10）と、RTX 5080 と RTX 3060 のワークステーションです。それより多い GPU でも動くはずですが、ここではまだ試していません。結果を教えてください。
- **AMD や Intel の GPU は？** 対応していません。[nvtop](https://github.com/Syllo/nvtop) をどうぞ。
- **ウィンドウはどこまで小さくできますか？** 40×10 です。小さいとページが増え、内容は減りません。
- **ずっと動かしておく必要は？** 記録するには必要です。`tmux` に置いておきましょう。

<details>
<summary>ファイル</summary>

| 内容 | 場所 |
|---|---|
| 設定 | `~/.config/dgxtop/v2/config.json` |
| 履歴 | `~/.local/state/dgxtop/v2/recorded.sqlite3` |
| イベント、直近 24 時間と異常の前後の測定値 | `~/.local/state/dgxtop/v2/events.sqlite3` |
| ログ | `~/.local/state/dgxtop/v2/dgxtop.log` |

`XDG_CONFIG_HOME` と `XDG_STATE_HOME` に従います。バージョン 2 の記録は初回起動時に引き継ぎ、元のファイルは末尾に `.before-3` を付けて残します。
</details>

画像は実機で撮りました。ユーザー、ホスト、ドライブ、一部のプログラムの名前、パス、シリアル番号は置き換えてあります。

## 報告と参加

問題がある、または GPU の値が足りない？ `dgxtop --snapshot-json --redact` の出力を添えて [issue を開いてください](https://github.com/DennySORA/dgxtop/issues)。内部の仕組みは[プロジェクトページ](https://dennysora.me/en/projects/tools/dgxtop/#architecture)にあります。

[Apache-2.0](../LICENSE)
