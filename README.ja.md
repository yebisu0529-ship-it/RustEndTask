# RustEndTask (`ret`) v0.1.2

[English](README.md) | **日本語**

Windows 10 / 11 のタスクバー上のアプリアイコンを右クリックするだけで、タスクマネージャーを開かずに即座に「**タスクを終了**」（プロセスツリー強制終了）できる軽量な Rust 製常駐ツールです。

- **PowerShell コマンド一発で導入完了:** GitHub Releases から取得し、`SHA256SUMS.txt` で SHA-256 を自動検証して即稼働します。
- **Windows 10 / 11 両対応・DLL インジェクション不要:** `explorer.exe` を書き換えたり再起動したりせず安全に動作します。
- **標準右クリックメニューをそのまま保持:** 右クリック時に表示される Windows 標準メニューのすぐ上（または横）に、OS のダーク / ライトテーマに追従する Fluent 風「タスクを終了」バーを即座にドッキング表示します。
- **Windows の表示言語に自動追従:** `ja-JP` なら「タスクを終了」、`en-US` なら「End task」、簡体字中国語「结束任务」、繁体字中国語「結束工作」、韓国語「작업 끝내기」など 25 言語以上へ自動対応します。
- **安全なプロセスツリー強制終了:** 対象アプリと子プロセスを `TerminateProcess` で終了し、`explorer.exe` / `dwm.exe` 等のシステム重要プロセスは確実に保護します。管理者権限アプリに対してのみ `ERROR_ACCESS_DENIED` 時に UAC (`runas`) を起動します。

---

## クイックインストール（PowerShell 一発コマンド）

PowerShell で次を実行します。

```powershell
irm https://raw.githubusercontent.com/yebisu0529-ship-it/RustEndTask/main/install.ps1 | iex
```

これだけで GitHub Releases から最新 ZIP をダウンロードし、SHA-256 を検証したうえで `%LOCALAPPDATA%\RustEndTask\bin` へ配置し、ユーザー `PATH` 登録・Windows 起動時自動実行の登録・常駐デーモン `ret-host.exe` の起動まで一括完了します。

### オプション付きでインストールする場合

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/yebisu0529-ship-it/RustEndTask/main/install.ps1))) -NoStartup
```

- `-NoStartup`: Windows 起動時の自動実行登録をスキップ
- `-NoPath`: ユーザー `PATH` への追加をスキップ
- `-NoStart`: ファイル配置のみ行い常駐プロセスを起動しない
- `-Version v0.1.2`: 指定バージョンのリリースを導入
- `-InstallDir <Path>`: インストール先ディレクトリを変更（既定: `%LOCALAPPDATA%\RustEndTask`）

### アンインストール

```powershell
ret uninstall
```

または PowerShell からワンライナーで削除できます。

```powershell
irm https://raw.githubusercontent.com/yebisu0529-ship-it/RustEndTask/main/uninstall.ps1 | iex
```

---

## ソースからビルドする場合

Windows 上に Rust（MSVC ツールチェーン）が必要です。

```powershell
git clone https://github.com/yebisu0529-ship-it/RustEndTask.git
cd RustEndTask
cargo build --release --workspace
.\target\release\ret.exe install
```

---

## CLI コマンド一覧

```text
ret install [--no-startup] [--no-path] [--no-start]
ret uninstall
ret start | stop | status [--json]
ret run
ret kill --pid <PID>... [--tree] [--no-uac] [--silent] [--json]
ret i18n [--lang <TAG>] [--json]
ret doctor [--json]
ret logs [--lines N]
ret probe-taskbar [--json]
```

## 仕組み

1. `WH_MOUSE_LL` フックが `WM_MOUSEMOVE` をゼロ処理で素通ししつつ、`WM_RBUTTONDOWN` / `WM_RBUTTONUP` 座標だけをバックグラウンドのホストウィンドウへ通知します。
2. タスクバー（`Shell_TrayWnd` / `Shell_SecondaryTrayWnd`）上の右クリックを検知すると、専用スレッドの UI Automation ワーカーが押下時点でボタンの `Appid` を取得し（Windows 11 XAML アイランドのコンテナ判定時は子孫要素ヒットテストへ自動フォールバック）、実行中ウィンドウ群を 5 段階で照合して UWP アプリ（`ApplicationFrameHost.exe`）の実プロセス PID も特定します。
3. 未起動のピン留めアイコン、スタート / 検索 / 通知領域アイコン、`explorer.exe` などのシステム保護プロセスにはバーを表示しません。
4. Windows 標準の右クリックメニューの位置とモニター DPI・個人用設定（ダーク / ライトモード）を自動取得し、フォーカスを奪わない（`WS_EX_NOACTIVATE`）ボタンバーを直上に表示します。
5. ボタンをクリックすると標準メニューを閉じたうえで、PID 再利用防止の生成時刻チェック付きで子プロセスから順にプロセスツリーを強制終了します。

## バイナリサイズ

`--release` (`lto = "fat"`, `codegen-units = 1`, `opt-level = 3`, `strip = true`) での計測値:

- `ret-host.exe` (常駐トレイ / フック本体): `438,272 bytes` (`約 428 KiB`)
- `ret.exe` (CLI / インストーラー): `1,156,608 bytes` (`約 1.10 MiB`)

## ライセンス

[MIT](LICENSE)
