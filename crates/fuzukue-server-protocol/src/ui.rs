//! Live post stream. Never persist commands, handles, or receipts in chat history.
use crate::DocumentLocator;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Window,
    Tab,
    Active,
    Files,
    Chat,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    View,
    Change,
    Confirm,
}

pub struct Spec {
    pub name: &'static str,
    pub scope: Scope,
    pub policy: Policy,
    pub fields: &'static [&'static str],
    pub description: &'static str,
}

// The desk schema, validated wire enum and documentation share these rows.
macro_rules! actions {
    ($($variant:ident $name:literal $scope:ident $policy:ident [$($field:ident),*] $label:literal;)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        pub enum Action { $(#[serde(rename=$name)] $variant,)* }
        impl Action {
            pub const ALL: &'static [Self] = &[$(Self::$variant,)*];
            pub fn spec(self) -> Spec {
                match self { $(Self::$variant => Spec {
                    name: $name, scope: Scope::$scope, policy: Policy::$policy,
                    fields: &[$(stringify!($field)),*], description: $label,
                },)* }
            }
        }
    };
}

actions! {
    MenuCreate "menu_create" Window Change [query] "ファイル・追加メニューで chat_new・memo_new・file_create_dialog を選択";
    GroupDissolve "research_dissolve_review" Window View [line] "研究グループの解散確認を表示、確定は本人";
    Report "github_report_dialog" Window View [] "GitHub 報告の入力画面を表示、送信は本人";
    MenuItem "menu_choose" Window View [query] "開いたメニューの安全な項目を操作名で実行";
    AddMenu "menu_add" Window View [] "＋の追加ポップアップを表示";
    TabMove "tab_move" Tab Change [line] "同じ固定区分内で指定したタブ位置に移動（この窓）";
    SearchOpen "search_open" Window View [line] "横断検索の結果を番号で開く";
    SidebarWidth "sidebar_width" Window Change [column] "サイドバー幅をピクセルで保存（180～480）";
    PaneWidth "pane_width" Window Change [column] "右ペイン幅をピクセルで保存（220～620）";
    FolderPath "files_path" Files View [query] "選択中の環境の絶対フォルダに移動";
    Breadcrumb "files_crumb" Files View [line] "パンくずの番号に移動（1 はルート）";
    RootSelect "files_environment" Files View [query] "一覧に表示された環境名を選択";
    ColumnToggle "files_column" Files Change [query] "size・modified の表示切替";
    ColumnWidth "files_width" Files Change [query,column] "size・modified の幅を保存（64～400 px）";
    OtherPane "files_other_pane" Files View [] "反対側にプレビューを開く（読解中は位置を保って移動）";
    Compare "editor_compare" Active View [] "保存競合時の比較を表示";
    SaveAll "editor_save_all" Active Confirm [] "変更した TeX 子ファイルを含めて保存";
    SaveAbsolute "editor_save_environment" Active Confirm [] "書込可能な環境の絶対パスの原稿を保存";
    FindFold "editor_find_ignore_case" Active View [query] "大文字小文字を区別せず検索";
    ReplaceAll "editor_replace_all" Active Confirm [query,text] "ソース内で検索語を完全一致で一括置換";
    BlockEdit "markdown_edit" Active Change [line] "Markdown の指定ブロックを編集状態にする";
    TexEdit "tex_edit" Active Change [line] "組版本文の指定ブロックを編集状態にする";
    TexMath "tex_math" Active Change [line] "組版の指定数式を展開して編集";
    TexChild "tex_child" Active View [query] "読込済み子ファイルへ移動";
    Inverse "tex_inverse" Active View [page,column,line] "PDF の横・縦座標（1～10000）からソースを検索";
    YumarkPage "yumark_page" Active View [page] "Yumark の指定ページを組版表示";
    YumarkZoom "yumark_zoom" Active View [] "Yumark の幅合わせと等倍を切替";
    Yumark "yumark_toggle" Active View [] ".yu の組版プレビューを切替";
    OutputPdf "tex_output_pdf" Active View [] "原稿に対応する出力 PDF を開く";
    CitePick "citation_select" Active View [query,line] "引用検索で指定番号の候補を選択、挿入は本人";
    Bibliography "citation_bibliography" Active View [query,page] "引用文献一覧を絞り込み指定ページを表示";
    Proposal "document_compare" Chat View [line] "未決の編集提案の差分を表示";
    Reconnect "document_reconnect" Active Change [query] "既存の文書会話を選択";
    AnotherChat "document_new_chat" Active Change [] "文書に新しい会話を作成";
    PdfText "pdf_text" Active View [page,column,line,end_column,end_line] "PDF の文字範囲を選択（横・縦 1～10000）";
    PdfRect "pdf_rect" Active View [page,column,line,end_column,end_line] "PDF の矩形を選択（左上・右下 1～10000）";
    OutlineGo "pdf_outline_goto" Active View [line] "目次の項目番号からページへ移動";
    ReaderText "reading_text" Files View [page,column,line,end_column,end_line] "読解 PDF の文字範囲を選択（横・縦 1～10000）";
    ReaderRect "reading_rect" Files View [page,column,line,end_column,end_line] "読解 PDF の矩形を選択（左上・右下 1～10000）";
    StudySelect "reading_select" Files View [line,column,end_column] "解説段落内で文字範囲を選択";
    MarkNew "annotation_create" Files Change [query] "選択にマーカーを追加（yellow・green・blue・pink）";
    MarkColor "annotation_color" Files Change [line,query] "マーカー番号と色名で変更、注釈は保持";
    PaperScan "supplements_scan" Files Change [] "PDF から補足候補を検出";
    PaperAbsent "supplements_absent" Files Change [] "補足資料なしと記録";
    PaperOpen "supplements_open" Files View [line,page] "資料番号とページで開く";
    PaperReturn "supplements_return" Files View [] "元の論文のしおりに戻る";
    PaperLink "supplements_link" Files Change [line,page,text] "選択位置と資料番号・ページをラベルで関連付け";
    PaperToggle "supplements_toggle" Files Change [line] "図の解説対象を番号で切替";
    PaperImport "supplements_import" Files Change [] "ローカル資料の選択を開く、取込は本人";
    SlideQuote "slides_quote" Files Change [line] "引用・解説候補の番号で追加";
    SlideBlank "slides_blank" Files Change [] "空白スライドを追加";
    SlidePage "slides_page" Files Change [query] "page は現在ページ、area は選択領域を追加";
    SlideFrames "slides_beamer" Files Change [] "表示中の Beamer フレームを追加";
    SlideUndo "slides_undo" Files Change [] "デッキの直前の編集を取り消す";
    SlideText "slides_text" Files Change [text] "文字要素の下書きを開始、確定は本人";
    SlideChange "slides_change" Files Change [] "選択要素を編集（図形は塗り切替、文字確定は本人）";
    SlideBox "slides_box" Files Change [] "枠を追加";
    SlideAdjust "slides_adjust" Files Change [query,column] "left・right・up・down・wider・narrower・taller・shorter と移動量";
    QuestionNew "research_create" Window Change [query,text] "送信元の問いと論点を作成";
    QuestionEdit "research_edit" Window Change [line,query,text] "現行の問いを番号で編集";
    QuestionArchive "research_archive" Window Change [line] "現行の問いを番号でアーカイブ";
    QuestionPreview "research_preview" Window View [line] "問いの投稿確認を表示、送信は本人";
    BreakQuote "research_quote" Window Change [text] "休憩室の空の引用欄に入力";
    CardPin "research_pin" Tab Change [] "指定タブを研究の机に固定";
    CardMove "research_move" Window Change [line,column] "カード番号と移動先グループ番号を指定";
    GroupRename "research_group_name" Window Change [line,text] "グループ名を番号で変更";
    MemoAppend "memo_append" Tab Change [text] "保存済みメモの末尾に追記、自動保存";
    ThreadArchive "chat_archive" Tab Change [] "送信元以外の下書きのない会話をアーカイブ";
    ChatDraft "chat_draft" Chat Change [text] "会話の下書きに追記、送信は本人";
    Followup "chat_followup" Chat Change [line,text] "後続依頼の変更案を入力、反映は本人";
    ResultOpen "work_result" Chat View [query] "結果 ID で本文を表示";
    Issues "github_issues" Chat View [] "紐付け済み課題一覧を開く、変更・送信は本人";
    FontSelect "font_select" Window Change [query,text,column] "ui・editing の書体（default で標準）とサイズを指定";
    Usage "usage_refresh" Window View [] "使用量・上限を再取得して表示を更新";
    GroupCreate "research_group_create" Window Change [text] "机にグループを追加";
    CardStep "research_step" Window Change [line,query] "グループ内でカードを up・down に一つ移動";
    PlanPrepare "plan_prepare" Window Change [] "送信内容の確認画面を準備、実行は本人";
    PlanBookRole "plan_book_role" Window Change [query,text] "教科書設定の planner・writer の役割を light・heavy・bulk で仮指定";
    PlanSearch "plan_search" Window Change [] "下書きの検索欄で登録資料の本文を検索";
    PlanContinue "plan_continue" Window Change [] "登録資料の検索を続行";
    PlanStructure "plan_structure" Window View [line] "資料番号で目次構成を確認";
    PlanRead "plan_read_page" Window Change [query] "下書きのページ欄を使用し text・visual で PDF を読む";
    PlanSupplement "plan_supplement" Window Change [line,query] "補足資料番号と text・visual を指定して読む";
    PlanPage "plan_open_page" Window View [line] "引用候補の PDF を元のページで開く";
    PlanVisit "plan_visit" Window View [line] "グループ内のカードを番号で開く";
    PlanVisitChat "plan_visit_chat" Window View [line] "工程番号から関連する仕事の会話を開く";
    PlanRequest "plan_request" Window Change [] "計画案の依頼を送信元の問いの下書きに用意、投稿は本人";
    PlanBack "plan_back" Window View [] "読取画面から戻る、入力の破棄は不可";
    PlanReload "plan_reload" Window View [] "概要で計画を再読込";
    FilesPreview "files_preview" Files View [query] "一覧のパスを指定して同じフォルダの解説とともにプレビュー";
    FilesHide "files_close_preview" Files View [] "入力中でないプレビューを閉じる";
    PreviewUp "preview_scroll_up" Active View [] "読取プレビューを一行上へスクロール";
    PreviewDown "preview_scroll_down" Active View [] "読取プレビューを一行下へスクロール";
    NoteDraft "annotation_draft" Files Change [text] "選択中のマーカーの空の注釈に下書きを入力、保存は本人";
    FilesOutput "files_output_pdf" Files View [] "プレビュー中の TeX 原稿を開き出力 PDF を表示";
    PlanConfigure "plan_configure" Window View [] "実行準備画面を開く、実行は本人";
    PlanPick "plan_pick" Window Change [line] "実行準備画面で工程番号の選択切替";
    PlanRole "plan_role" Window Change [query] "準備中の役割を light・heavy・bulk から選択";
    PlanChat "plan_chat" Window Change [line] "実行準備画面で会話番号を指定";
    PlanChats "plan_chats" Window View [] "仕事の取込元会話一覧を表示";
    PlanTodos "plan_todos" Window View [line] "会話番号で仕事の一覧を取得";
    PlanTodoStep "plan_todo_step" Window Change [line] "仕事の番号で新規工程案を作成";
    PlanAllPdf "plan_all_pdf" Window Change [] "目標画面の PDF 資料を一括選択";
    PlanCite "plan_cite" Window Change [line] "節に資料の引用候補を追加";
    PlanPdfList "plan_pdf_list" Window View [] "資料 PDF の選択一覧を切替";
    PlanOpen "plan_open" Window View [line] "グループ番号で研究計画を開く";
    PlanGoal "plan_goal" Window View [] "目標と資料の編集画面を表示";
    PlanStep "plan_step" Window View [line] "工程番号で編集画面を表示（末尾の次は新規）";
    PlanField "plan_field" Window Change [line,text] "計画の空の入力欄を番号で指定して記入";
    PlanMaterial "plan_material" Window Change [line] "目標画面で資料番号の選択切替";
    PlanDependency "plan_dependency" Window Change [line] "編集中の工程で依存先の工程番号を切替";
    PlanLink "plan_link" Window Change [line] "編集中の工程でカード番号の関連付け切替";
    PlanTodo "plan_todo" Window Change [line] "編集中の工程で仕事の候補番号を切替";
    PlanMove "plan_move" Window Change [line,column] "入替可能な工程の順序を交換";
    PlanBook "plan_book" Window View [] "教科書の設定を開く";
    PlanDraft "plan_draft" Window View [line] "節の下書きを開く";
    PlanArtifact "plan_artifact" Window View [line] "工程の成果物を表示";
    PlanImport "plan_import" Window Change [text] "工程案を解析し取込前の比較を表示";
    PlanDelete "plan_delete_review" Window View [line] "工程の削除確認を表示、決定は本人";
    PlanSubmit "plan_submit_review" Window View [line] "工程の提出画面を開く、決定は本人";
    PlanReview "plan_review" Window View [line] "工程の検収画面を表示、決定は本人";
    PlanAsk "plan_ask" Window View [] "計画の依頼画面を表示、送信は本人";
    PlanPdf "plan_pdf" Window View [line] "下書きで使用する資料番号を選択";
    PlanSupplements "plan_supplements" Window View [] "計画の PDF 補足資料一覧を切替";
    TabFocus "tab_focus" Tab View [] "指定タブを選択";
    TabPin "tab_pin" Tab Change [] "タブをピン留め";
    TabUnpin "tab_unpin" Tab Change [] "ピン留めを解除";
    TabClose "tab_close" Tab Change [] "タブを閉じる。未保存時は確認を表示";
    TabRename "tab_rename" Tab View [] "名前変更ダイアログを開く";
    TabRestore "tab_restore" Window Change [] "直前に閉じたタブを復元";
    TabRefresh "tab_refresh" Window View [] "タブ一覧を再取得";
    Previous "previous_work" Window View [] "前の作業に戻る";
    Switch "switch_work" Window View [] "作業切替ダイアログを開く";
    Home "workspace_home" Window View [] "研究の全体像を開く";
    Research "research_open" Window View [] "研究の机を開く";
    ResearchRefresh "research_refresh" Window View [] "研究の机を更新";
    Sidebar "sidebar_toggle" Window View [] "サイドバーの表示を切り替える";
    SearchQuery "search_query" Window View [query] "横断検索の検索語を指定";
    Search "search_toggle" Window View [] "横断検索の表示を切り替える";
    References "references_open" Window View [] "参照ペインを表示";
    History "history_open" Window View [] "履歴ペインを表示";
    Inbox "inbox_open" Chat View [] "受信箱を表示";
    Work "work_open" Chat View [] "仕事の進捗とTODOを表示";
    Desk "desk_activity" Chat View [] "受付の進捗を表示";
    PaneClose "pane_close" Window View [] "右ペインを隠す";
    FilesMain "files_main" Window View [] "中央にファイル一覧を開く";
    FilesRight "files_right" Window View [] "右にファイル一覧を開く";
    RowNext "files_next" Files View [] "一覧の次の行に移動";
    RowPrevious "files_previous" Files View [] "一覧の前の行に移動";
    RowFirst "files_first" Files View [] "一覧の先頭に移動";
    RowLast "files_last" Files View [] "一覧の末尾に移動";
    RowSelect "files_select" Files View [query] "現在の一覧でパスが一致する行を選択";
    RowFolder "files_enter" Files View [query] "現在の一覧でパスが一致するフォルダに移動";
    FilesRefresh "files_refresh" Files View [] "フォルダ一覧を再取得";
    FilesBack "files_back" Files View [] "前のフォルダに戻る";
    FilesForward "files_forward" Files View [] "次のフォルダへ進む";
    FilesRoots "files_roots" Files View [] "環境一覧に戻る";
    SortName "files_sort_name" Files View [] "名前順の切替";
    SortKind "files_sort_kind" Files View [] "種類順の切替";
    SortSize "files_sort_size" Files View [] "サイズ順の切替";
    SortModified "files_sort_modified" Files View [] "更新順の切替";
    FolderOfFile "file_folder" Active View [] "表示中のファイルの親フォルダを開く";
    PreviewFile "file_preview" Active View [] "テキスト・画像を右にプレビュー";
    ReadFile "file_reader" Active View [] "読解タブを開く";
    ReaderPanel "reading_panel" Files View [] "解説パネル表示の切替";
    ReaderPapers "reading_papers" Files View [] "補足資料の表示切替";
    ReaderSlides "reading_slides" Files View [] "スライド編集画面の切替";
    ReaderTerm "reading_term" Files View [query] "表示中の解説段落の用語定義を切替";
    ReaderPage "reading_page" Files View [page] "読解中の PDF のページへ移動";
    ReaderJump "reading_jump" Files View [line] "指定した解説段落に移動";
    PaperList "supplements_list" Files View [] "補足資料の一覧に戻る";
    PaperAdd "supplements_add_dialog" Files View [] "補足資料の追加画面を表示";
    PaperHistory "supplements_history" Files View [] "補足資料の閲覧履歴を表示";
    PaperLinks "supplements_links" Files View [] "補足資料のリンクを表示";
    PaperFigure "supplements_figure" Files View [] "図の登録画面を表示";
    PaperDetail "supplements_detail" Files View [line] "番号で資料の詳細を表示";
    PaperReview "supplements_review" Files View [line] "番号で取得候補の確認画面を表示。取得は本人";
    SlideImport "slides_import_dialog" Files View [] "スライドの取込画面を表示";
    SlideEdit "slides_edit" Files View [] "作成済みスライドの編集画面を表示";
    SlideReview "slides_review" Files View [] "書き出し前の確認画面を表示";
    SlideGo "slides_goto" Files View [page] "スライド番号で移動";
    SlideSelect "slides_select" Files View [line] "スライドの要素を番号で選択";
    ReaderNote "annotation_edit" Files Change [] "選択箇所の注釈入力欄を開く";
    ReaderMark "annotation_jump" Files View [line] "保存済みマーカーを番号で表示";
    FilePicker "file_picker" Window View [] "ファイル選択を開く";
    FolderPicker "folder_picker" Window View [] "フォルダ選択を開く";
    PathPicker "path_picker" Window View [] "パス指定を開く";
    FileCreate "file_create_dialog" Window Change [] "新規ファイルの作成画面を開く";
    AddFolder "folder_add_dialog" Window Change [] "参照フォルダの追加画面を開く";
    MemoOpen "memo_open" Window View [query] "保存済みメモを ID で開く";
    MemoFocus "memo_focus" Tab View [] "表示中のメモ入力欄にフォーカス";
    NewMemo "memo_new" Window Change [] "空のメモを作成";
    NewChat "chat_new" Window Change [] "新しい会話を作成";
    ChatAttachment "chat_attachment_dialog" Chat Change [] "添付するファイルの選択画面を開く";
    ChatFocus "chat_focus" Chat View [] "メッセージ入力欄にフォーカス";
    ChatUp "chat_scroll_up" Chat View [] "会話履歴を一行上にスクロール";
    ChatDown "chat_scroll_down" Chat View [] "会話履歴を一行下にスクロール";
    ChatOlder "chat_older" Chat View [] "会話履歴の前のページを取得";
    ChatAll "chat_all_history" Chat View [] "会話の先頭まで履歴を取得";
    Todo "work_todo" Chat View [query] "指定TODOの仕様と関連ジョブの進捗を表示";
    Job "work_job" Chat View [query] "指定ジョブIDの進捗を表示";
    HistoryMore "history_more" Window View [] "履歴ペインの続きを読み込む";
    HistoryRefresh "history_refresh" Window View [] "履歴ペインを再取得";
    ResearchQuestions "research_questions" Window View [] "研究の問い一覧を開く";
    ResearchArchive "research_archive_view" Window View [] "送信元の研究の問いのアーカイブを表示";
    ResearchCurrent "research_current_view" Window View [] "送信元の研究の問いの現行分を表示";
    ResearchResume "research_resume" Window View [] "研究の再開画面を開く";
    ResearchBreak "research_break" Window View [] "送信元の会話で休憩室を開く";
    ResearchNote "research_note" Window Change [] "机のメモ入力を開始";
    ThemeDark "theme_dark" Window Change [] "ダークテーマに変更";
    ThemeLight "theme_light" Window Change [] "ライトテーマに変更";
    SoundEnable "notification_enable" Window Change [] "通知音を有効化";
    SoundDisable "notification_disable" Window Change [] "通知音を無効化";
    Settings "settings_open" Window View [] "全体設定を開く";
    Connection "connection_dialog" Window View [] "接続の追加画面を開く";
    Sound "notification_test" Window View [] "通知音を試聴";
    UpdateReview "update_review" Window View [] "再起動せずに更新通知を再表示";
    UpdateDismiss "update_dismiss" Window Change [] "表示中の更新通知を保留";
    FileMenu "menu_file" Window View [] "ファイルメニューを開く";
    ViewMenu "menu_view" Window View [] "表示メニューを開く";
    ConnectionMenu "menu_connection" Window View [] "接続メニューを開く";
    DeveloperMenu "menu_developer" Window View [] "開発版の更新メニューを開く";
    MenuClose "menu_close" Window View [] "メニューを閉じる";
    Source "editor_source" Active View [] "ソース表示に切り替える";
    Preview "editor_preview" Active View [] "本文・TeX組版表示に切り替える";
    GoTo "editor_goto" Active View [line,column] "行と列に移動";
    Select "editor_select" Active View [line,column,end_line,end_column] "終了位置の直前まで選択";
    SelectAll "editor_select_all" Active View [] "全文選択";
    Find "editor_find" Active View [query] "大文字小文字を区別して検索";
    FindNext "editor_next" Active View [] "次の検索結果";
    FindPrevious "editor_previous" Active View [] "前の検索結果";
    FindClose "editor_search_close" Active View [] "検索を閉じる";
    Replace "editor_replace" Active Confirm [text] "選択範囲を置換。空選択なら挿入";
    Undo "editor_undo" Active Confirm [] "編集を取り消す";
    Redo "editor_redo" Active Confirm [] "編集をやり直す";
    Save "editor_save" Active Confirm [] "現在のソースを保存";
    ReferenceToggle "document_reference_toggle" Active View [] "資料の表示切替";
    ReferencePick "document_reference_pick" Active View [] "資料選択画面を開く";
    PreviewBack "preview_back" Active View [] "読取専用プレビューの参照元に戻る";
    CitationSearch "citation_search" Active View [query] "検索語を指定して引用候補を表示";
    CitationCheck "citation_check" Active View [] "保存済み本文の引用を再検査";
    CitationKey "citation_key" Active View [query] "引用キーを指定して引用元の位置一覧を表示";
    Cite "citation_picker" Active View [] "引用の挿入画面を開く";
    Locations "citation_locations" Active View [] "引用元の位置一覧を開く";
    SyncTex "tex_show_pdf" Active View [] "現在位置に対応するPDFを表示";
    PdfOutline "pdf_outline_toggle" Active View [] "PDF目次の表示切替";
    PdfPage "pdf_page" Active View [page] "指定ページへ移動";
    PdfNext "pdf_next" Active View [] "次のページ";
    PdfPrevious "pdf_previous" Active View [] "前のページ";
    PdfZoomIn "pdf_zoom_in" Active View [] "拡大";
    PdfZoomOut "pdf_zoom_out" Active View [] "縮小";
    PdfReset "pdf_reset" Active View [] "倍率を戻す";
    PdfWidth "pdf_fit_width" Active View [] "幅に合わせる";
    PdfFit "pdf_fit_page" Active View [] "ページに合わせる";
    PdfFind "pdf_find" Active View [query] "PDFの文字列検索を開始";
    PdfSearch "pdf_search_toggle" Active View [] "PDF内検索の表示切替";
    PdfNextMatch "pdf_next_match" Active View [] "次のPDF検索結果";
    PdfPrevMatch "pdf_previous_match" Active View [] "前のPDF検索結果";
    PdfSelect "pdf_select_toggle" Active View [] "文字選択モードの切替";
    PdfArea "pdf_area_toggle" Active View [] "領域選択モードの切替";
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Args {
    pub tab: Option<u32>,
    pub line: Option<u32>,
    pub column: Option<u32>,
    pub end_line: Option<u32>,
    pub end_column: Option<u32>,
    pub page: Option<u32>,
    pub text: Option<String>,
    pub query: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    State,
    AppView {
        tab: u32,
    },
    AppCall {
        tab: u32,
        session: String,
        revision: u64,
        name: String,
        arguments: serde_json::Map<String, serde_json::Value>,
    },
    /// Validate the exact active editor and surface its originating chat for human review.
    Review {
        tab: u32,
        action: Action,
    },
    Open {
        document_id: String,
        locator: DocumentLocator,
        line: Option<u32>,
        column: Option<u32>,
        page: Option<u32>,
        paper: bool,
    },
    Run {
        action: Action,
        args: Args,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Applied,
    Queued,
    Confirmation,
    Busy,
    Stale,
    Unavailable,
    OutOfRange,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A local built-in app, with its own handle distinct from any document.
    App,
    Document,
    Memo,
    Conversation,
    Files,
    FilesRight,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tab {
    pub tab: u32,
    pub kind: Kind,
    pub source: bool,
    pub active: bool,
    pub pinned: bool,
    pub dirty: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowState {
    pub sidebar: bool,
    pub search: bool,
    pub menu: bool,
    pub research: bool,
    pub update: bool,
    pub right: Option<Pane>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pane {
    References,
    Progress,
    History,
    Inbox,
    Files,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub sequence: u32,
    pub status: Status,
    pub window: WindowState,
    pub tabs: Vec<Tab>,
    pub blocked: bool,
    /// Only used between the owning editor and the approval service. Never
    /// forward document identifiers to the desk model.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub review_children: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppSnapshot>,
}

/// The app may include unsaved text in a live view. Calls acknowledge only
/// the sharing session and its new revision, so retries never replay a view.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppSnapshot {
    pub session: String,
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub screen: Vec<serde_json::Value>,
}

impl std::fmt::Debug for AppSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppSnapshot")
            .field("revision", &self.revision)
            .finish_non_exhaustive()
    }
}
