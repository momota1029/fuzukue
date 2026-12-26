# v3 のヘッドレス撮影のシナリオ

[撮影手順](headless.md)に沿って、環境変数を `bash scripts/shot.sh --fuzukue-v3` の前に指定します。

| 対象 | 環境変数 |
| --- | --- |
| 初回の画面、テンプレート、研究 | `V3_SHOT_HOME=1` |
| 原稿の引用とコメント | `V3_SHOT_COMMENTS=1` |
| 原稿と下書きのタブを再起動後に復元 | `V3_SHOT_RESTORE_TABS=1` |
| アプリ別の対話と添付 | `V3_SHOT_APP_TABS=1` |
| 対話の履歴を読み返している間のスクロール位置 | `V3_SHOT_SCROLL=1` |
| 複数の接続先と編集 | `V3_SHOT_SERVERS=1` |
| 別の接続先の原稿を対話から保存、実行中の依頼を中断 | `V3_SHOT_WORKSPACES=1` |
| 研究フォルダ、資料庫と変更案の承認 | `V3_SHOT_PROJECT=1` |
| ［確認］でスキルの変更案を読み、端末に保存 | `V3_SHOT_STARTERS=1 V3_SHOT_SKILLS=apply` |
| アプリの再読み込みと、［編集のみ］でスキルを作業コピーに自動保存 | `V3_SHOT_STARTERS=1 V3_SHOT_SKILLS=local` |
| スキルの Draft PR と本体の Issue 作成画面（模擬 GitHub） | `V3_SHOT_STARTERS=1 V3_SHOT_SKILLS=pr` または `issue` |
| 変換済みの自己完結した図を開く | <code>V3_SHOT_DIAGRAM=/path/to/main.yu</code> |
| <code>scripts/test-jsclasses.py --only sloped</code> の出力で斜めの式を直接編集し、作業コピーの保存と元ファイルの不変を確認 | <code>V3_SHOT_SLOPED=/path/to/sloped/out/main.yu</code> |
| TeX の節と数式の対応表 | `V3_SHOT_PROJECT=1 V3_SHOT_TEX=math` |
| 共著者の分割原稿を取り込む、競合の選択、通知のみ・オフ・再開 | `V3_SHOT_TEX_SYNC=1` |
| ソースから紙面へ移動、保存と自動保存、手動のみ | `V3_SHOT_PAGES=locate`。サーバー組版を検査するときは `V3_SHOT_REMOTE_PREVIEW=1` を併用 |
| 未対応の数式を含む原稿の自動保存と対話の権限切り替え | `V3_SHOT_PROJECT=1 V3_SHOT_TEX=permissions` |
| 分割原稿の対話からの自動保存、途中経過、保存後の編集 | `V3_SHOT_PROJECT=1 V3_SHOT_TEX=auto-chat` |
| スライドの図形移動とページ追加 | `V3_SHOT_PROJECT=1 V3_SHOT_TEX=frames` |
| 執筆用カードの編集・検証状態の差分・対話からの保存 | `V3_SHOT_PROJECT=1 V3_SHOT_TEX=cards` |
| 対話で文献の利用条件の変更と利用先を確認 | `V3_SHOT_PROJECT=1 V3_SHOT_TEX=literature` |
| カードから原稿を作り、執筆画面で編集・取り消し・再読込 | `V3_SHOT_PROJECT=1 V3_SHOT_TEX=cards-yu` |
| 設定画面のモデル名、使い分けの条件、推論の強さ | `V3_SHOT_MODELS=1` |
| フォルダ内の TeX をまとめて移行 | `V3_SHOT_PROJECT=1 V3_SHOT_TEX=batch` |
| 同名の TeX をそれぞれのフォルダに自動保存 | `V3_SHOT_PROJECT=1 V3_SHOT_TEX=auto-batch` |
| 対話で分割原稿の移行を依頼し、`output/` の PDF 照合、進捗・保存・差分の反映を確認 | `V3_SHOT_PROJECT=1 V3_SHOT_TEX=chat` |
| Beamer の分割原稿を移行し、対話で編集 | `V3_SHOT_PROJECT=1 V3_SHOT_TEX=edit` |

ほかの検査と必要なツールは[回帰検査の一覧](experiments/fuzukue-v3.md#linux-のデモと回帰検査)にあります。
旧クライアント用の JSON と実行方法は[当時のシナリオ一覧](https://github.com/momota1029/fuzukue/blob/e1c5d8d96bd2ff4536261d870863f7bb32868bf3/docs/headless-scenarios.md)から参照できます。
