# v3 のヘッドレス撮影のシナリオ

[撮影手順](headless.md)に沿って、環境変数を `bash scripts/shot.sh --fuzukue-v3` の前に指定します。

| 対象 | 環境変数 |
| --- | --- |
| 初回の画面、テンプレート、研究 | `V3_SHOT_HOME=1` |
| 原稿の引用とコメント | `V3_SHOT_COMMENTS=1` |
| Yumark 記事の本文と全文、リンク・太字、取り消し、外部更新、下書き作成と入力直後の保存 | `V3_SHOT_BLOG=1`。暗色テーマでは `V3_SHOT_DARK_PAPER=1` を併用 |
| 通常の文書で紙面から本文へ切り替え、全文で区切りを壊して復旧、紙面へ戻る | `V3_SHOT_BLOG=body` |
| 紙面の見出しと数式の展開、余白のクリック、閉じ記号の削除と復旧 | `V3_SHOT_PAPER_EDIT=1`。サーバー組版では `V3_SHOT_REMOTE_PREVIEW=1` を併用 |
| 語・段落の選択、書式の重ね掛けと解除、見出しと行内数式の往復、取り消し | `V3_SHOT_PAPER_EDIT=format`。明度反転時は `V3_SHOT_DARK_PAPER=1` を併用 |
| ［外観］で PDF の明度反転を切り替え、連続するページの図と埋め込み PDF、再起動、選択、書き出しを確認 | `V3_SHOT_PAPER_EDIT=dark` |
| 明度を反転した紙面での編集、診断と復旧 | `V3_SHOT_DARK_PAPER=1` を `V3_SHOT_PAPER_EDIT=1`、`repair`、`indent` のいずれかと併用 |
| 最初から組版できない原稿を修正して紙面を表示 | `V3_SHOT_PAPER_EDIT=repair` |
| 字下げした証明のコマンド行と数式を開く、再組版後に空行から入力を続ける、本文不足の診断から入力位置へ移動して復旧 | `V3_SHOT_PAPER_EDIT=indent` |
| ページの境界をスクロールして隣の本文を編集・取り消し | `V3_SHOT_PAGES=1` |
| 複数ページの順・逆方向の選択、Page Up / Down、自動スクロールと範囲の置換・取り消し | `V3_SHOT_PAGES=select` |
| 8 ページにわたる一つの字下げブロック内で、改ページや見出しを含む選択・置換・取り消し | `V3_SHOT_PAGES=indent` |
| キー・番号指定・前後のボタンでスライドを移動し、各ページで入力と取り消し | `V3_SHOT_PAGES=slides` |
| ページ番号のクリック、Ctrl+G、全角のページ番号と移動先への入力 | `V3_SHOT_PAGES=jump` |
| ［本］の挿入メニュー、円の挿入と取り消し、作図、12 人での分担 | `V3_SHOT_BOOK=1` |
| 円の例、真円の複製と微調整、曲線、多角形、手描き、Yulang のベジェ曲線と作図の取り消し | `V3_SHOT_DRAWING=paths` |
| 通過曲線の開閉、途中の点の追加・削除・移動、張りと塗り、原稿への挿入・再編集・取り消し | `V3_SHOT_DRAWING=through` |
| 通過点の全角座標入力、微調整、複数選択、整列、分割、延長、曲率表示、拡大と表示位置の移動 | `V3_SHOT_DRAWING=knots` |
| 角を含む輪、分割・結合、指定した点で開く操作、入力範囲の検査、組版後の再編集 | `V3_SHOT_DRAWING=corners` |
| 線を引いて点を追加、プレビューから `pt` を選択、改行だけの変更の取り消し、座標変更後の書式維持 | `V3_SHOT_DRAWING=precision` |
| 通過曲線の伸縮、15° 刻みの回転、角と塗りの維持、一部の点の移動、取り消し | `V3_SHOT_DRAWING=transform` |
| 一行の空の図の再編集、貼り付け時の寸法の引き継ぎ、未対応コードの拒否、重なり順・選択・取り消し・再編集 | `V3_SHOT_DRAWING=transfer` |
| 関数グラフの複数行入力、記号の挿入、範囲・係数の調整、式だけのコード編集、紙面からの再編集 | `V3_SHOT_DRAWING=plot` |
| 曲線を引いて振幅や周期を変更、比較線の追加、操作の中止、数値の係数化と固定、原稿への反映 | `V3_SHOT_DRAWING=pull` |
| 通過点または図形だけのコード編集、重複点の同期、隣の命令の保護、取り消しと原稿への反映 | `V3_SHOT_DRAWING=part` |
| 作図中の暗色テーマと明度反転した紙面 | `through`、`knots`、`corners`、`precision`、`transform`、`transfer` のいずれかと `V3_SHOT_DARK_PAPER=1` を併用。サーバーで組版する場合は `V3_SHOT_REMOTE_PREVIEW=1` も指定する。 |
| 変数を含む図を原稿のコードで編集。半径の変更・取り消しと構文エラー中の表示を確認 | `V3_SHOT_DRAWING=program` |
| 作図、Yulang の編集と修復、挿入後の本文入力、図の再編集と取り消し | 本文は `V3_SHOT_DRAWING=1`、スライドは `V3_SHOT_DRAWING=slides`。ページと作図の検査は `V3_SHOT_REMOTE_PREVIEW=1` でサーバー組版に切り替え可能 |
| 字下げしたスライドの中で作図、図のすべての行の字下げ、再編集と取り消し | `V3_SHOT_DRAWING=indent` |
| 原稿と下書きのタブを再起動後に復元 | `V3_SHOT_RESTORE_TABS=1` |
| アプリ別の対話と添付 | `V3_SHOT_APP_TABS=1` |
| 目次から節へ移動して元の行に戻り、［研究］で証明の起点から途中の手順を再開 | `V3_SHOT_APP_TABS=work` |
| 対話の履歴を読み返している間のスクロール位置 | `V3_SHOT_SCROLL=1` |
| 閉じた対話の順序、復元、自動アーカイブの設定と手動操作 | `V3_SHOT_THREADS=1` |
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
| PGFPlots の縦軸名を TeX から取り込み、関数の係数と凡例を Yumark から元の TeX に反映 | `V3_SHOT_TEX_SYNC=plot` |
| ソースから紙面へ移動、保存と自動保存、手動のみ | `V3_SHOT_PAGES=locate`。サーバー組版を検査するときは `V3_SHOT_REMOTE_PREVIEW=1` を併用 |
| 未対応の数式を含む原稿の自動保存と対話の権限切り替え | `V3_SHOT_PROJECT=1 V3_SHOT_TEX=permissions` |
| 分割原稿の対話からの自動保存、途中経過、保存後の編集 | `V3_SHOT_PROJECT=1 V3_SHOT_TEX=auto-chat` |
| スライドの図形移動とページ追加 | `V3_SHOT_PROJECT=1 V3_SHOT_TEX=frames` |
| 執筆用カードの編集・検証状態の差分・対話からの保存 | `V3_SHOT_PROJECT=1 V3_SHOT_TEX=cards` |
| 対話で文献の利用条件の変更と利用先を確認 | `V3_SHOT_PROJECT=1 V3_SHOT_TEX=literature` |
| カードから原稿を作り、執筆画面で編集・取り消し・再読込 | `V3_SHOT_PROJECT=1 V3_SHOT_TEX=cards-yu` |
| 設定画面のモデル名、使い分けの条件、Fast と推論の強さ | `V3_SHOT_MODELS=1` |
| フォルダ内の TeX をまとめて移行 | `V3_SHOT_PROJECT=1 V3_SHOT_TEX=batch` |
| 同名の TeX をそれぞれのフォルダに自動保存 | `V3_SHOT_PROJECT=1 V3_SHOT_TEX=auto-batch` |
| 対話で分割原稿の移行を依頼し、`output/` の PDF 照合、進捗・保存・差分の反映を確認 | `V3_SHOT_PROJECT=1 V3_SHOT_TEX=chat` |
| Beamer の分割原稿を移行し、対話で編集 | `V3_SHOT_PROJECT=1 V3_SHOT_TEX=edit` |

ほかの検査と必要なツールは[回帰検査の一覧](experiments/fuzukue-v3.md#linux-のデモと回帰検査)にあります。
旧クライアント用の JSON と実行方法は[当時のシナリオ一覧](https://github.com/momota1029/fuzukue/blob/e1c5d8d96bd2ff4536261d870863f7bb32868bf3/docs/headless-scenarios.md)から参照できます。
