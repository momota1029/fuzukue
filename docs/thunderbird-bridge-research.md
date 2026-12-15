# Thunderbird をメール同期に使う

Thunderbird が Microsoft 365 などのサービスにログインし、メッセージをローカルに同期します。fuzukue は `mail.toml` で指定したフォルダーの本文まで保存されたメールを読み取ります。fuzukue に大学アカウントのパスワードや OAuth トークンを設定する必要はありません。

**メールツールで取得したヘッダー・本文などは、ツール結果として利用中のモデル提供者へ送られます。** 設定する前に、所属機関の規則で外部モデルへのデータ送信が認められるか、対象フォルダーに機密情報が含まれないか確認してください。

## 初回の GUI 設定

1. Thunderbird のプロファイルマネージャー（`thunderbird -P`）で同期専用プロファイルを作成します。GUI で開き、メールアカウントを追加して OAuth ログインや MFA を済ませます。 [Thunderbird のプロファイルマネージャー](https://support.mozilla.org/ja/kb/profile-manager-create-and-remove-thunderbird-profiles)
2. アカウント設定のサーバー設定で、起動時の確認と定期的な新着確認を有効にします。IMAP の「同期とディスク領域」で、このコンピューターにメールを保持する設定と対象フォルダーのオフライン同期を有効にします。サブフォルダーは個別に選びます。対象フォルダーでオフラインでも本文が開けることを確認し、Thunderbird を完全に終了します。 [新着確認の設定](https://support.mozilla.org/en-US/kb/sending-and-receiving-messages-thunderbird#w_automatically-checking-for-new-messages) [IMAP の同期設定](https://support.mozilla.org/en-US/kb/imap-synchronization)
3. プロファイルとアカウントの保存場所を確認します。プロファイルは「ヘルプ → トラブルシューティング情報」、アカウントの保存先は「サーバー設定 → メッセージの保存先」で確認できます。次のコマンドは `profiles.ini` からプロファイルの候補を表示します。

```sh
fuzukue-server mail thunderbird profiles
```

Linux の通常版、Snap、Flatpak と macOS のホーム配下が対象です。プロファイルの登録場所が独自の場合は、`profiles.ini` があるディレクトリーの絶対パスを引数に渡します。同期専用 Thunderbird を WSL 上で動かす場合、WSL 内の Linux ファイルシステムにプロファイルを置きます。Windows 側ですでに Thunderbird を運用している場合は、以下のように WSL からその設定ディレクトリーを指定できます。Windows 側が同期を担当し、WSL 側の fuzukue は読み取りだけを行います。 [Thunderbird のプロファイル保存場所](https://support.mozilla.org/en-US/kb/profiles-where-thunderbird-stores-user-data)

```sh
fuzukue-server mail thunderbird profiles '/mnt/c/Users/WindowsUser/AppData/Roaming/Thunderbird'
```

## 読み取りを許可するフォルダー

`mail.toml` にアカウントを追加します。すでにある IMAP アカウントと共存できます。下のパスとフォルダー名は例です。

```toml
[[accounts]]
kind = "thunderbird"
name = "university"
user = "researcher@example.invalid"
profile = "/home/researcher/.thunderbird/example.sync"
store = "ImapMail/outlook.office365.com"
folders = { INBOX = "INBOX", Sent = "Sent Items", "研究/投稿" = "Research.sbd/Submissions" }
```

- `profile` には `profiles` コマンドが表示した絶対パスを指定します。`store` はプロファイル内のアカウント別ディレクトリーを指定します。IMAP は `ImapMail/<名前>`、POP・ローカルフォルダーは `Mail/<名前>` です。同じサーバーのアカウントが複数あると保存先に番号が付く場合があるため、GUI に表示されるパスと照合します。
- `folders` の左側はメールツールで使う名前、右側は `store` からの相対パスです。mbox ならファイル、Maildir なら `cur` の親ディレクトリーを選びます。サブフォルダーには実ディスク上の `.sbd` を含めます。独自の保存先やシンボリックリンク経由の保存先は対象外です。
- 許可フォルダーの既定は空です。`mail_folders` には選んだフォルダーだけが出ます。`search_mail` の既定は `INBOX`、`mail_thread` と `mail_journal` の探索範囲は同じアカウントの許可フォルダーです。検索結果の `id` を本文取得などにそのまま渡します。Thunderbird の結果では数値の `uid` は空です。Gmail 固有の検索構文は IMAP の Gmail アカウントで使えます。
- `draft_mail` はプロジェクトの `outbox/` に下書きの `.eml` を保存します。Thunderbird ソースでは、同期サービスと作成画面が同じプロファイルを使う可能性があるため、GUI の自動起動を省きます。サービスを停止してから Thunderbird でファイルを開き、利用者本人が確認して送信します。

## Linux / WSL の systemd ユーザーサービス

`PROFILE` に同期用の絶対パス、`TB` に Linux 側の Thunderbird 実行ファイルの絶対パスを設定します。通常版なら環境に応じて例の `/usr/bin/thunderbird` を変え、Snap では `/snap/bin/thunderbird` を使います。WSL は systemd が利用できるディストリビューションで、利用者のセッションから実行します。 [WSL の systemd 設定](https://learn.microsoft.com/ja-jp/windows/wsl/systemd)

```sh
PROFILE='/home/researcher/.thunderbird/example.sync'
TB='/usr/bin/thunderbird'
mkdir -p ~/.config/systemd/user
fuzukue-server mail thunderbird unit "$PROFILE" "$TB" \
  > ~/.config/systemd/user/fuzukue-thunderbird.service
systemctl --user daemon-reload
systemctl --user enable --now fuzukue-thunderbird.service
systemctl --user status fuzukue-thunderbird.service
```

Flatpak では実行ファイルを Flatpak に変え、`unit "$PROFILE" /usr/bin/flatpak --flatpak` として、Flatpak がアクセスできるプロファイルを選びます。Linux / WSL で純粋なヘッドレスモードが動かず `xvfb-run` が利用できる場合は、`unit "$PROFILE" "$TB" --xvfb /usr/bin/xvfb-run` で仮想画面を使う unit を生成できます。`--xvfb` では Thunderbird の通常の画面が仮想画面上で動きます。unit を差し替えたら `systemctl --user daemon-reload` と `systemctl --user restart fuzukue-thunderbird.service` を実行します。

同じプロファイルを GUI で開く前に `systemctl --user stop fuzukue-thunderbird.service` を実行します。GUI を完全に終了したら `systemctl --user start fuzukue-thunderbird.service` で再開できます。自動起動を解除するには `systemctl --user disable --now fuzukue-thunderbird.service` を使います。WSL 自体が停止している間は同期されません。

## macOS の LaunchAgent

macOS にログインした利用者の Terminal で実行します。`--log` を付けると定期確認の診断ログも出力します。

```sh
PROFILE="$HOME/Library/Thunderbird/Profiles/example.sync"
TB='/Applications/Thunderbird.app/Contents/MacOS/thunderbird'
AGENT="$HOME/Library/LaunchAgents/org.fuzukue.thunderbird.plist"
DOMAIN="gui/$(id -u)"
mkdir -p "$HOME/Library/LaunchAgents"
fuzukue-server mail thunderbird agent "$PROFILE" "$TB" \
  --log "$HOME/Library/Logs/fuzukue-thunderbird.log" > "$AGENT"
plutil -lint "$AGENT"
launchctl bootstrap "$DOMAIN" "$AGENT"
launchctl print "$DOMAIN/org.fuzukue.thunderbird"
```

GUI の前に `launchctl bootout "$DOMAIN/org.fuzukue.thunderbird"` で停止します。GUI を完全に終了したら `launchctl bootstrap "$DOMAIN" "$AGENT"` で再開できます。次回ログイン以降の自動起動も解除する場合は、停止後に生成した plist を `LaunchAgents` から移動します。 [Apple の LaunchAgent ガイド](https://developer.apple.com/library/archive/documentation/MacOSX/Conceptual/BPSystemStartup/Chapters/CreatingLaunchdJobs.html)

生成する起動コマンドには `--new-instance -profile <絶対パス>` を付けます。別の実行中インスタンスへ起動要求を転送せず、指定したプロファイルを使います。同じプロファイルへの同時起動は Thunderbird のロックに委ねます。両方を起動した場合はサービスを停止し、ロックファイルは削除しないでください。 [Gecko の起動引数とプロファイルロック](https://searchfox.org/firefox-main/source/toolkit/xre/nsAppRunner.cpp)

## 同期と再認証の診断

```sh
fuzukue-server mail thunderbird status university 60
```

`status` は許可フォルダーごとに mbox または `cur` の更新時刻を見ます。既定では更新が 60 分以上ない場合に通知します。新着が少ない場合やファイルの更新が遅れる場合にも通知されます。着信があるはずなら、サービスの稼働状態と Thunderbird のアカウント設定を確認します。

Linux では `journalctl --user -u fuzukue-thunderbird.service --since '1 hour ago'` が定期確認ログを表示します。最近のログを利用者だけが読めるファイルに保存し、`status university 60 /絶対パス/ログ` として渡すと、定期確認が認証プロンプト待ちで見送られた記録を検出します。macOS では `--log` で指定したファイルを渡せます。記録はそのプロファイル内のアカウントに関する手掛かりで、特定の OAuth トークンが失効したという診断ではありません。再認証が必要ならサービスを止め、GUI で再認証してから再開します。

### ソースで確認できたことと実機で確認すること

- 公式ヘルプでは、起動時の新着確認と実行中の定期確認を指定できます。`nsMsgBiffManager` のタイマーは、接続が処理中の場合や、認証に入力画面が必要な場合に当該回の確認を見送ります。IMAP のオフライン同期は別の処理です。アイドル時に対象フォルダーを確認し、起動直後や未ログインの場合は見送る経路があります。 [Thunderbird の新着確認設定](https://support.mozilla.org/en-US/kb/sending-and-receiving-messages-thunderbird#w_automatically-checking-for-new-messages) [定期確認の実装](https://searchfox.org/comm-central/source/mailnews/base/src/nsMsgBiffManager.cpp#541) [IMAP のオフライン同期](https://searchfox.org/comm-central/source/mailnews/imap/src/nsAutoSyncManager.cpp#737) [オフライン保存の確定処理](https://searchfox.org/comm-central/source/mailnews/base/src/nsMsgDBFolder.cpp#1387)
- Gecko には Linux と macOS 用のヘッドレス起動分岐があります。実 Thunderbird を起動していないため、配布版ごとの起動、Microsoft 365 の OAuth 更新、対象フォルダーの本文と添付の継続同期、Exchange・Microsoft Graph の保存形式、WSL の Windows マウント上での更新検出は未確認です。 [Thunderbird の Microsoft プロトコル対応](https://support.mozilla.org/en-US/kb/thunderbird-and-exchange) [Gecko のヘッドレス起動](https://searchfox.org/firefox-main/source/toolkit/xre/nsAppRunner.cpp#10071)

### 読み取り側の制限

mbox と Maildir は Mork 1.4 の `.msf` で確定したメッセージと保存位置を照合します。IMAP の mbox では移動・削除後も古い内容が残ることがあるため、インデックスから消えた位置は読み取り対象から外します。Maildir は `cur` のファイルを読みます。保存先やインデックスが読み取り中に更新された場合は、メールなしと解釈せず検索し直してください。Thunderbird がディスクに反映していない状態変更を、fuzukue は検知できません。 [IMAP の削除処理](https://searchfox.org/comm-central/source/mailnews/imap/src/nsImapMailFolder.cpp#8511) [Maildir の確定処理](https://searchfox.org/comm-central/source/mailnews/local/src/nsMsgMaildirStore.cpp#745) [Mork のパーサー](https://searchfox.org/comm-central/source/mailnews/db/mork/morkParser.cpp)

`.msf` はフォルダーあたり 32 MiB まで、メッセージは 48 MiB まで対応します。未対応のインデックス形式や読み取り中の不整合はエラーを返します。大きすぎるメッセージや部分取得フラグのあるメッセージは読み飛ばします。ローカルのジャーナル検索は各許可フォルダーの候補を新しい順に最大 500 通まで扱い、候補がそれ以上あると `truncated` を返します。
