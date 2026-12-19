#!/usr/bin/env python3
"""Regenerate or check the Japanese MCP action matrix and source index."""
from pathlib import Path
import argparse
import re

ROOT = Path(__file__).resolve().parents[1]
CLIENT = ROOT / "crates/fuzukue/src/client"
PROTO = ROOT / "crates/fuzukue-server-protocol/src"
ROW = re.compile(r'^\s*(\w+) "(\w+)" (\w+) (\w+) \[([^]]*)\] "([^"]+)";', re.M)
EVENT = re.compile(r'\.(on_[a-z_]+|intercept_keystrokes|context_menu)\s*(?:::<[^>]+>)?\(')
FUNCTION = re.compile(r'\bfn\s+(\w+)\b')
ID = re.compile(r'(?:touch_button|Button::new|item|menu_action|\.id|desk_ui::action|\.label|\.text|\.tooltip)\(\s*(?:format!\()?"([^"\n]+)"')
HANDLER = re.compile(r'\b(?:this|client|viewer|editor|input|setting|self)\.(\w+)\(|(?:Client|Self|Action|Tool|TabAction)::(\w+)')
UI = ROW.findall((PROTO / "ui.rs").read_text())
YUMARK = {"yumark_page", "yumark_zoom"}
PROMPTS = {name for _, name, _, policy, *_ in UI if policy == "Confirm"}
SHORTCUTS = [
    ("Ctrl/Cmd+Shift+K（引用対応の原稿）","citation_picker"),
    ("Alt+←（読取プレビュー）","preview_back"), ("↑ / ↓（読取プレビュー）","preview_scroll_up / preview_scroll_down"),
    ("Alt+← / →（一覧）","files_back / files_forward"), ("↑ / ↓（一覧）","files_previous / files_next"),
    ("Home / End（一覧）","files_first / files_last"), ("Enter（一覧）","files_enter / files_preview / open_file"),
    ("Esc（メニュー）","menu_close"), ("Esc（検索）","search_toggle"),
    ("↑ / ↓（検索）","search_open（番号指定）"),("Enter（検索）","search_open"),
    ("↑ / ↓ / Tab / Shift+Tab（フォルダ選択）","本人"), ("Ctrl+Enter（フォルダ選択）","本人"),
    ("← / → / Enter / Space / Esc（フォルダ選択）","本人"), ("Enter（パス指定）","本人"),
    ("↑ / ↓ / Enter / Esc（引用選択）","本人"), ("↑ / ↓ / Enter / Esc（作業切替）","本人"),
    ("Ctrl+B（作業切替）","本人"),("↑ / ↓（会話入力の端）","chat_scroll_up / chat_scroll_down"),
    ("Ctrl+B","sidebar_toggle"), ("Ctrl/Cmd+K","search_toggle"), ("Ctrl/Cmd+O","file_picker"),
    ("Ctrl/Cmd+S","editor_save"), ("Ctrl+Shift+T","tab_restore"), ("Ctrl+Tab","previous_work"),
    ("Ctrl+Shift+F","folder_add_dialog"), ("Ctrl+Shift+H","workspace_home"), ("Ctrl+Shift+O","switch_work"),
]
ENUM_MAP = {
    "apps":{"Add":"本人（新しい作業領域）","Select":"手動（作業領域の選択）","Close":"本人（作業領域を閉じる）"},
    "FolderAction":{"Open":"folder_picker","OpenFile":"file_picker","Create":"file_create_dialog","Browse":"本人"},
    "Tool":{"Cite":"citation_picker","Pdf":"tex_show_pdf","Locations":"citation_locations","Reference":"document_reference_toggle"},
    "MenuGroup":{"File":"menu_file","Connection":"menu_connection","View":"menu_view","Developer":"menu_developer"},
    "TabAction":{"AppChat":"本人（アプリからの投稿）","Startup":"内部","Refresh":"tab_refresh","OpenDocument":"open_file","OpenQuestion":"本人（本文の問い）",
        "Open":"tab_focus","CreateMemo":"memo_new","OpenCreated":"内部","OpenChatDocument":"open_file",
        "OpenPaper":"open_paper","Close":"tab_close","SetPinned":"tab_pin / tab_unpin","Restore":"tab_restore"},
    "paper":{"Show":"supplements_list ほか","Fetch":"supplements_review（取得は本人）"},
    "studio":{"Screen":"slides_import_dialog / slides_edit / slides_review","Go":"slides_goto","Select":"slides_select"},
}
HANDLERS = {
    "select_row":"files_select", "activate_row":"files_enter / files_preview / open_file", "travel":"files_back / files_forward",
    "show_work":"work_open / work_job / work_todo","load_listing":"files_refresh", "switch_folder":"file_folder",
    "edit_note":"research_note","open_research":"research_open","select_right_area":"pane_close ほか",
    "open_files":"files_main / files_right","open_queued_documents":"open_paper","open_folder_overview":"file_folder",
    "global_settings":"settings_open","pick_reference_folder":"folder_add_dialog",
    "connection_dialog":"connection_dialog","pick_document_path":"path_picker",
    "create_thread":"chat_new","create_memo":"memo_new","close_tab":"tab_close",
    "set_tab_pinned":"tab_pin / tab_unpin","activate_tab":"tab_focus","close_main_menu":"menu_close",
    "open_tab_rename":"tab_rename","open_document_rename":"tab_rename","restore_tab":"tab_restore",
    "toggle_sidebar":"sidebar_toggle","toggle_search":"search_toggle","open_document_id":"open_file",
    "previous_work":"previous_work","switch_work":"switch_work","workspace_home":"workspace_home",
    "refresh_research":"research_refresh","show_questions":"research_questions / research_resume",
    "open_break":"research_break","choose_files":"chat_attachment_dialog","load_older_history":"chat_older",
    "save_source":"editor_save","switch_source":"editor_source / editor_preview",
    "insert_citation":"citation_picker","show_in_pdf":"tex_show_pdf","show_citing_locations":"citation_locations",
    "toggle_reference":"document_reference_toggle","pick_reference":"document_reference_pick",
    "toggle_paper":"reading_papers","toggle_slides":"reading_slides","toggle_sort":"files_sort_name ほか",
    "load_commits":"history_refresh / history_more","preview_chat_file":"file_preview",
}
ROUTES = {
    "ListFiles":"workspace_list","ListEnvironmentFiles":"workspace_list","ReadDocumentRange":"workspace_read",
    "ListEditorTabs":"ui_state","OpenEditorTab":"open_file / tab_focus","SetEditorTabPinned":"tab_pin / tab_unpin",
    "CloseEditorTab":"tab_close","RestoreEditorTab":"tab_restore","CreateMemo":"memo_new","GetMemo":"memo_read",
    "CreateFile":"file_create_dialog","RenameDocument":"tab_rename","WriteDocument":"editor_save",
    "CheckCitations":"citation_check","SearchCitations":"citation_search","ListCitationLocations":"citation_locations","LocateSourceInPdf":"tex_show_pdf",
    "ResearchOverview":"workspace_home","ResearchDesk":"research_questions","ListReferenceFolders":"references_open",
    "WatchClientUpdates":"update_review","ListAttachments":"inbox_open","RestoreTab":"tab_restore",
    "CreateThread":"chat_new","RenameThread":"tab_rename","ListRecentDocuments":"file_picker",
}
# Review the native choice, not just the name of the surrounding button.
ENUM_MAP["TabAction"].update(OpenManuscriptPdf="files_output_pdf", OpenQuestion="本人（本文の問い）",
                             OpenChatDocument="open_file（会話リンクは本人）")
ENUM_MAP["paper"].update(Scan="supplements_scan", Add="supplements_add_dialog（登録は本人）",
    Import="supplements_import", Absent="supplements_absent", Open="supplements_open",
    Return="supplements_return", Connect="supplements_link", Toggle="supplements_toggle", Unlink="本人（解除）")
ENUM_MAP["studio"].update(Return="reading_slides", Import="slides_quote", Blank="slides_blank",
    Page="slides_page", Frames="slides_beamer", Undo="slides_undo", AddText="slides_text",
    Change="slides_change", Apply="本人（確定）", Cancel="本人（破棄）", Box="slides_box", Adjust="slides_adjust")
ENUM_MAP["organize"]={"Edit":"research_move / research_step など", "Rename":"research_group_name"}
ENUM_MAP["editor"]={
    "Back":"plan_back（入力の破棄は本人）", "PickStep":"plan_pick", "BookRole":"plan_book_role",
    "Search":"plan_search / plan_structure", "ContinueSearch":"plan_continue", "CancelSearch":"本人（検索中断）",
    "ChoosePdf":"plan_pdf", "PdfList":"plan_pdf_list", "ReadPage":"plan_read_page",
    "Supplements":"plan_supplements", "SelectSupplement":"plan_supplement", "OpenPage":"plan_open_page",
    "AddPdfs":"plan_all_pdf", "Cite":"plan_cite", "Exclude":"本人（引用を除外）",
    "PickRole":"plan_role", "PickChat":"plan_chat", "Prepare":"plan_prepare", "Pause":"本人（実行制御）",
    "Stop":"本人（実行制御）", "Reload":"plan_reload", "Show":"下記 Page 参照", "Toggle":"plan_material",
    "Dependency":"plan_dependency", "Link":"plan_link", "Todo":"plan_todo", "Move":"plan_move",
    "Reopen":"本人（検収を戻す）", "Save":"本人（編集・削除の決定）", "Check":"下記 Check 参照",
    "Parse":"plan_import", "Request":"plan_request（投稿は本人）", "Visit":"plan_visit", "VisitChat":"plan_visit_chat",
}
ENUM_MAP["Page"]={
    "Summary":"plan_open / plan_back", "Book":"plan_book", "Draft":"plan_draft", "Configure":"plan_configure",
    "Dispatch":"plan_prepare（送信は本人）", "Artifact":"plan_artifact", "Goal":"plan_goal", "Step":"plan_step / plan_todo_step",
    "Delete":"plan_delete_review", "Submit":"plan_submit_review", "Review":"plan_review", "Ask":"plan_ask",
    "Chats":"plan_chats", "Todos":"plan_todos", "Import":"plan_import", "Preview":"plan_import",
}
ENUM_MAP["Check"]={
    "Resume":"本人（再開）","Dispatch":"plan_prepare（実行は本人）","Continue":"本人（続行）",
    "Retry":"本人（再試行）","Adopt":"plan_artifact（採用は本人）","Goal":"plan_goal（確定は本人）",
    "Approve":"本人（計画の承認）","Submit":"plan_submit_review（提出は本人）","Review":"plan_review（検収は本人）",
}

HANDLERS.update(
    open_chat_document="open_file（文書リンク）", open_conversation="tab_focus（開いた会話）",
    preview_document_edit="document_compare", compare_draft="editor_compare", toggle_yumark="yumark_toggle",
    yumark_mut="yumark_zoom", turn_yumark="yumark_page",
    toggle_slide_list="手動（スライド一覧の開閉）", open_manuscript_pdf="files_output_pdf",
    open_in_other_pane="files_other_pane", open_search_result="search_open", get_result="work_result",
    close_files="tab_close", activate_files="tab_focus", set_desk_pin="research_pin（タブ）",
    preview_research="research_preview", edit_research="research_create / research_edit",
    show_question_archive="research_archive_view / research_current_view", show_resume="research_resume",
    edit_followup="chat_followup", name_group="research_group_create / research_group_name",
    drop_on_desk="research_pin / research_move", edit_desk="research_move / research_step など",
    open_plan="plan_open", desk_home="workspace_home", open_desk_card="plan_visit（計画内）",
    refresh_citations="citation_check", fetch_literature="citation_bibliography", show_locations="citation_key",
    edit_block="markdown_edit", scroll_history_line="chat_scroll_up / chat_scroll_down",
    close_right_area_button="pane_close", peek_at_job="work_job", open_folder_tab="file_folder / files_enter",
    menu_action="menu_choose ほか（項目ごとの制限あり）", play="notification_test",
    read="入力欄・表示状態の参照（確定は本人）",
)
# An event registration can serve several different choices. Qualify ambiguous
# callbacks by source and function. Unknown files remain visible in the index.
CONTROLS = {
    "sidebar/apps":"手動（アプリと作業領域の切替・追加・終了）",
    "app_chat_bar":"本人（アプリのチャット）",
    "rich_document/yumark_app/layout":"手動（Inbox のタブ切替）",
    "rich_document/yumark_app/view":"本人（表示・共有・下書き）",
    "rich_document/yumark_app/view.node":"yumark_app_call（登録した操作）",
    "attachments":"inbox_open / chat_attachment_dialog（転送・再試行は本人）",
    "chat_reply":"本人（コピー・リンク遷移）",
    "chat_settings":"本人（会話・モデル・並行数設定）",
    "client_push/dev":"本人（開発版通知）", "client_push":"update_dismiss",
    "connections":"connection_dialog（接続・確定は本人）", "desk_ui":"共通ダイアログを閉じる操作は本人",
    "developer":"menu_developer（配布切替は本人）",
    "document_browser/creation":"file_create_dialog（名前の確定は本人）",
    "document_browser/picker":"folder_picker / file_picker（選択は本人）",
    "document_browser/tree":"file_picker（ツリー表示・パスのコピー・OS 表示は本人）",
    "document_browser/workspace":"folder_add_dialog（登録は本人）",
    "document_browser":"folder_picker / path_picker（確定は本人）",
    "document_commands":"document_compare（適用・棄却は本人）",
    "document_rename":"tab_rename（確定は本人）", "enrollment_commands":"本人（鍵の送信）",
    "files_tab/reader/paper":"補足資料の Action を参照",
    "files_tab/reader/studio/view":"スライドの Action を参照",
    "files_tab/reader/view":"reading_jump / annotation_edit（確定は本人）",
    "files_tab/reader":"内部（読解位置の追従）",
    "files_tab/view":"files_main / files_right（表示・行の操作）",
    "followups":"chat_followup（保存・取消は本人）", "fonts":"font_select",
    "github/inbox":"inbox_open（転送・ブラウザーは本人）",
    "github/issues":"github_issues（連携・返信は本人）", "github/report":"本人（アカウント・内容・送信）",
    "github":"github_issues（アカウント・報告は本人）",
    "history_pages":"history_more", "inline_progress":"desk_activity（引用・詳細操作は本人）",
    "main.worker_controls":"本人（作業役への回答）", "main.permission_menu":"本人（権限）",
    "main.conversation_row":"本人（根拠表示・コピー）", "main.conversation":"本人（回答・判断・再試行）",
    "main.render":"内部（ウィンドウ・操作の記録）",
    "manuscript_comments/handoff":"本人（投稿内容の確認）",
    "manuscript_comments/inspector":"手動（本文の問い・出典）",
    "manuscript_comments/panel":"手動（原稿コメントの選択・編集）",
    "navigation":"switch_work（一覧からの確定は本人）",
    "reading/supplements/viewer":"supplements_open（別窓の操作は本人）",
    "research/sources/sheet":"手動（出典シート・固定）",
    "research/sources/view":"手動（問いの出典）",
    "research/view/home":"workspace_home（履歴の削除は本人）",
    "research/view/organize":"research_move / research_group_name（解散は本人）",
    "research/view/overview":"research_open（概要のページ操作・割当は手動）",
    "research/view/plans":"研究計画の Action / Page / Check を参照",
    "research/view/resume":"research_resume（リンクからの再開は手動）",
    "research/view/take_break_view":"research_break / research_quote（復元・送信は本人）",
    "research/view":"research_questions（別会話・関連資料は手動）",
    "rich_document/citations/diagnostics":"citation_check",
    "rich_document/citations/locations/review":"citation_key（個別の位置への移動は手動）",
    "rich_document/citations/locations":"citation_locations / citation_key（絞り込みの切替は手動）",
    "rich_document/citations":"citation_search / citation_select（挿入は本人）",
    "rich_document/diagram":"手動（図の選択・編集）","rich_document/figures":"手動（図の表示）",
    "rich_document/reader":"手動（読者向け表示、比較、コメント）",
    "rich_document/remote/conflict":"editor_compare（コピー・再読込は本人）",
    "rich_document/remote":"内部（表示・スクロール位置）",
    "rich_document/synctex_navigation":"tex_inverse", "rich_document/tex":"tex_edit / tex_math（問い・コメントは手動）",
    "rich_document/workspace":"document_reference_toggle / tex_output_pdf",
    "rich_document/yumark/paper":"内部（紙面の位置計測）",
    "rich_document/yumark/placement":"手動（配置枠のドラッグ・確定）",
    "rich_document":"手動（原稿の図・資料・表示・編集確定）",
    "right_area.right_pane_divider":"pane_width", "right_area":"references_open（設定・履歴圧縮は本人）",
    "sidebar.sidebar_divider":"sidebar_width", "sidebar.search_panel":"search_query / search_open",
    "sidebar":"tab_focus / tab_move（名前の確定は本人）", "sizes":"本人（ダイアログを閉じる）",
    "tabs.install_tab_handlers":"内部（ウィンドウの終了・イベント）",
    "tabs.tab_notice":"tab_close（破棄の決定は本人）",
    "title_bar/resident_setting":"本人（常駐設定・停止）",
    "title_bar.title_add":"menu_add", "title_bar.title_add_menu":"menu_add / file_picker",
    "title_bar.connection_dialog":"connection_dialog（接続確定は本人）",
    "title_bar.global_settings":"settings_open / theme_dark / theme_light / notification_enable / notification_disable",
    "title_bar.title_drag_region":"OS（移動・最大化）","title_bar.touch_title_bar":"OS（ウィンドウ操作）",
    "title_bar":"menu_file / menu_view / menu_connection / menu_developer",
    "work_pane":"work_open（履歴の移動は手動・統合の決定は本人）",
}
HANDLERS.update({"define":"reading_term","show_mark":"annotation_jump","open_path":"files_path",
    "press_paper":"手動（紙面の選択・編集）",
    "drop_picture":"本人（画像の取り込み）","toggle_paper_view":"手動（紙面とソースの切替）",
    "reading-toggle":"reading_panel","paper":"reading_papers","slides":"reading_slides",
    "client-update-dismiss":"update_dismiss","question-mark-{byte}":"手動（本文の問い）",
    "load_preview":"file_preview","row_key":"files_select / files_enter / files_preview","refresh":"files_refresh",
    "navigate":"files_crumb / files_environment","measure_width":"内部（計測）",
    "desk-dissolve":"本人（グループ解散）","plan-dissolve":"本人（計画の破棄）"})
ROUTES.update(GetRateLimits="usage_refresh", ListGitHubIssues="github_issues", GetGitHubIssue="github_issues",
    ListGitHubInbox="inbox_open",ListGitHistory="history_refresh / history_more", RunningWorkStatus="running_work_status",
    UpdateStatus="update_review", GetThreadPage="chat_older / chat_all_history", SaveMemo="memo_append",
    GetResult="work_result", ChangeFollowup="chat_followup（保存は本人）", RegisterDocument="open_file",
    GetDocument="open_file", ListDocuments="file_picker", ListDocumentRoots="files_roots",
    ListEnvironments="files_environment", ResolveEnvironmentPath="open_file / files_path",
    ListLegacyTabDocuments="file_picker（移行は本人）", ReadPdfBatch="pdf_page / plan_read_page",
    ReadYumarkImage="内部（紙面の画像）", ImportYumarkImage="本人（画像の取り込み）", YumarkImageData="内部（画像の転送）",
    ReadFileChunk="open_file", ReadFileStream="open_file", ReadDocument="open_file", LocatePdf="tex_output_pdf",
    ListCitationLiterature="citation_bibliography", GetDocumentEditProposal="document_compare",
    PreviewDocumentEdit="document_compare", ReconnectDocument="document_reconnect",
    NewDocumentConversation="document_new_chat",SetThreadArchived="chat_archive",
    BreakHistory="research_break",PlanDestination="plan_prepare",List="research_questions",Get="research_questions",
    Save="research_create / research_edit / research_archive")
for name in """ReconnectBackend CompactContext GitHubStatus CreateGitHubReport LinkGitHubIssue UnlinkGitHubIssue
ReplyToGitHubIssue SetGitHubIntake ForwardGitHubIssue ForwardGitHubComment RetryIntegration RunningWorkChallenge
GetChatDefaults SetChatDefaults GetRoleModelSettings StreamRoleModelSettings SetRoleModel GetConversationModelSettings
SetConversationModelSettings GetConversationModelChoices GetConversationModel SetConversationModel
AddDevelopmentEnvironment AddReferenceFolder RegenerateReply FetchClientUpdate MigrateDocument Answer Cancel
TakeBreak DispatchStep CancelStep""".split():
    ROUTES[name]="本人（設定・実行・確定）"
for name in """Hello ListThreads RecordDocumentPreview WatchEditorTabDrafts SyncEditorTabDrafts
CloseEditorTabDraftSession EditorTabDraftCheck RecordEditorTabUse ListSidebarItems OpenCreatedDocument
SubscribeEditorTab SubscribeEditorTabWithDocumentEvents WatchEditorTabOpenWork WatchOpenWork GetThread
GetThreadWithDocumentEvents GetChatModels WatchConversationAlerts ManagedUpdateStatus BeginAttachment
AppendAttachment FinishAttachment ReadAttachment WatchFile ExternalEvent Subscribe""".split():
    ROUTES[name]="内部（同期・購読・データ転送）"


HUMAN = re.compile('approv|permission|secret|enroll|credential|grant|discard|push|publish|delete|remove|send|post|restart|apply.*update|export|unregister|token|clipboard|paste',re.I)


def table(header):
    return ["| " + " | ".join(header.split()) + " |", "|"+"---|"*len(header.split())]


def row(*cells):
    return "| " + " | ".join(str(c).replace("|",r"\|").replace("\n"," ") for c in cells) + " |"


def inventory():
    rows = ["# 受付 MCP 操作対応表", "",
        "操作名と条件の原本は [ui.rs](../crates/fuzukue-server-protocol/src/ui.rs)。再生成は \x60python3 -I -B scripts/ui-action-inventory.py\x60、差分検査は同じコマンドに \x60--check\x60 を付ける。",
        "既存ツール、呼び出し例、制限、検証手順は [利用ガイド](mcp-actions.md)、操作箇所ごとの未対応候補は [画面と通信の索引](mcp-surfaces.md) を参照。",
        "",f"## ui_action の {len(UI)} 操作","",
        "全行に action と request_id が必須。表には追加引数を示す。tab は同じ投稿の ui_state で取得する。画面遷移中、変換中、ダイアログ表示中は実行を止める。",
        "Plan モードでは表示のみ。要承認は同じ投稿で開いた書込可能な登録先に限定。環境パスへの保存は editor_save_environment に限る。本人の承認後に選択・本文・子ファイル・リビジョン・タブ世代を再照合する。",
        "型検査は catalog_matches_wire_actions_and_rejects_undeclared_arguments、通信は ui_round_trip、実接続での検査は [desktop_mcp](testing.md#受付の-mcp) を参照。全操作でダイアログ表示中の拒否を検査する（一部はサーバーで拒否）。",
        "「受領」は正常系の応答を照合する操作。ダイアログ表示や非同期処理の開始を含む。完了や画面の検査範囲は [撮影手順](headless.md#受付-mcp-からの画面操作) を参照。「条件付受領」は外部の Yumark エンジン指定時のみ。「承認待ち」は別々の一時環境で本人向けの承認表示と原本の不変を照合し、返答せず終了する。承認後の編集・保存は未検査。", ""]
    rows += table("action 追加引数 必要な状態 権限 効果 検査 制限")
    scope_label = {"Window":"送信窓","Chat":"送信元会話を選択","Files":"表示中の一覧","Tab":"開いているタブ","Active":"同一投稿の open_file で開いた選択文書"}
    policy_label = {"View":"表示","Change":"変更","Confirm":"要承認"}
    fixture=(ROOT/"crates/fuzukue-server/tests/resident_desk.py").read_text()
    shot=fixture.split('if original in ("Fixture live UI",')[1].split('if original == "Fixture discuss observations":')[0]
    shot+=(ROOT/"crates/fuzukue-server/tests/desktop_mcp.py").read_text()
    prompts=(ROOT/"crates/fuzukue-server/tests/desktop_mcp.rs").read_text()
    if "catalog[group::3]" not in fixture or "expect_error=True,**args" not in fixture:
        raise ValueError("Missing modal rejection sweep")
    handlers = "\n".join((CLIENT/p).read_text() for p in ["ui.rs","rich_document/workspace/desk_actions.rs","files_tab.rs","files_tab/reader.rs","files_tab/reader/paper.rs","files_tab/reader/studio.rs","research/desk_actions.rs"])
    assert len({name for _,name,*_ in UI})==len(UI)>0
    for variant,name,scope,policy,fields,label in UI:
        if not re.search(r"\b"+variant+r"\b",handlers):
            raise ValueError(f"{name} has no client reference")
        args = (["tab"] if scope in ["Tab","Active","Files"] else []) + fields.replace(","," ").split()
        check = "型＋拒否"
        if name in PROMPTS:
            if '"'+name+'"' in prompts:
                check += "＋承認待ち"
        elif name in YUMARK:
            check += "＋条件付受領"
        elif name=="settings_open" or '"'+name+'"' in shot:
            check += "＋受領"
        gap = {
            "files_preview":"query は行の完全なパス。新しい tab は受領結果で取得",
            "files_close_preview":"未保存入力がある場合は拒否。閉じるとハンドルが変わる",
            "files_output_pdf":"TeX のプレビューに限定。候補が複数ある場合の選択は本人",
            "annotation_draft":"既存の注釈や下書きは置換不可。保存・破棄は本人",
            "menu_choose":"query は現在のメニューの表示操作名。許可リストのみ",
            "menu_create":"query は操作名。作成ダイアログの確定は本人",
            "tab_move":"line は固定区分内の位置。窓の更新後も保持、再起動時は解除",
            "files_path":"query は絶対パス。秘密情報のパス・親参照は不可",
            "files_environment":"query は重複しない環境表示名",
            "files_other_pane":"読解中の未保存入力や移動先の読解表示がある場合は拒否",
            "editor_save_environment":"書込可・保護外の環境。子ファイル同時保存不可",
            "editor_save_all":"変更した子のパスも提示。登録先が異なる場合は不可",
            "editor_replace_all":"query は検索語、text は置換後の文字列。大文字小文字を区別",
            "markdown_edit":"編集用 ID のあるブロック。本文確定は本人",
            "tex_child":"query は読込済み子のパス。組版表示のみ",
            "tex_inverse":"参照 PDF と同期情報が必要。結果の移動は非同期",
            "citation_select":"query は検索語、line は候補番号、挿入は本人",
            "citation_bibliography":"query は引用キー、page は一覧のページ",
            "document_reconnect":"query は既存の会話 ID。親の変更を検査",
            "research_edit":"query は問い、text は改行区切りの論点。既存の出典は保持",
            "research_create":"query は問い、text は改行区切りの論点",
            "research_move":"line は机上のカード、column は移動先の区分",
            "memo_append":"選択中・未変更で保存中でないメモに限定",
            "chat_draft":"追記のみ。送信中の入力・作業役への回答中は不可",
            "chat_followup":"line は後続依頼の番号。適用は本人",
            "slides_adjust":"query は方向、column は 1～960。範囲内の変更のみ",
            "supplements_import":"OS の選択と取込は本人",
            "plan_field":"line は入力欄番号、text は内容。既存の入力は置換不可",
            "plan_prepare":"確認画面の準備のみ。実行・承認は本人",
            "plan_continue":"同じ投稿で開いた下書きで未検索のページが残る場合のみ",
            "history_more":"履歴ペインを開き、読み込み完了後に続きがある場合のみ",
            "history_refresh":"履歴ペインの読み込み中は拒否",
            "plan_open":"line はグループ番号。新規なら目標入力から開始",
            "citation_search":"query は検索語。挿入は本人","citation_key":"query は引用キー",
            "memo_open":"query は memo_search の id","memo_focus":"選択中のメモのみ",
            "reading_term":"query は表示段落の用語","reading_page":"読解中の PDF 限定",
            "files_select":"query は行の完全なパス","files_enter":"query はフォルダ行の完全なパス",
            "work_todo":"query は当該会話の TODO ID（文字列）","pdf_find":"文字抽出完了は非同期",
            "tab_close":"送信元・保存中・入力中の読解タブは不可","tab_restore":"直近のみ","tab_focus":"一覧右側は再表示",
            "file_preview":"PDF は open_file","file_reader":"画像単体は不可","editor_preview":"Markdown・TeX",
            "editor_save":"保存完了は別途確認。子ファイル同時保存は不可","editor_replace":"8 KiB 以下",
            "update_review":"既存の通知のみ。再起動は本人","update_dismiss":"処理中は不可",
            "menu_developer":"開発版のみ","work_job":"query は当該会話のジョブ ID",
            "reading_jump":"line は解説番号","annotation_jump":"line はマーカー番号",
            "chat_attachment_dialog":"選択は本人","annotation_edit":"保存は本人",
        }.get(name)
        if gap is None:
            if name.startswith("plan_"): gap="同じ投稿で開いた計画の該当ページ。番号は 1 起点、確定は本人"
            elif name.startswith("yumark_"): gap="編集可能な .yu とローカルの組版エンジンが必要"
            elif "画面" in label or "選択を開く" in label or "ダイアログ" in label: gap="確定は本人"
            elif name.startswith("supplements_"): gap="読解中の補足資料。番号は 1 起点"
            elif name.startswith("slides_"): gap="スライド画面。番号は 1 起点。入力中は不可"
            elif name.startswith("pdf_"): gap="読込済み PDF"
            elif name.startswith(("reading_","annotation_")): gap="読解中のみ"
            elif name.startswith("editor_"): gap="テキスト入力欄が必要"
            elif name.startswith(("citation_","tex_")): gap="対応形式・通信機能が必要"
            else: gap="受領状態を確認"
        rows.append(row(f"\x60{name}\x60",", ".join(args) or "なし",scope_label[scope],policy_label[policy],label,check,gap))
    rows += ["", "## 検査範囲", ""]
    for label in ["型＋拒否＋受領","型＋拒否＋条件付受領","型＋拒否＋承認待ち","型＋拒否"]:
        count = sum(f"| {label} |" in line for line in rows)
        if count:
            rows.append(f"- {label} は {count} 件")
    return "\n".join(rows)+"\n"


def variants(path,enum):
    body=path.read_text().split("enum "+enum+" {",1)[1].split("\n}",1)[0]
    starts=list(re.finditer(r"^    ([A-Z]\w*)\b",body,re.M))
    for i,m in enumerate(starts):
        content=body[m.end():starts[i+1].start() if i+1<len(starts) else None]
        yield m[1],", ".join(re.findall(r"\b([a-z]\w*)\s*:(?!:)",re.sub(r"//[^\n]*","",content))) or "—"


def surfaces():
    labels={}
    for lang in ["ja","en"]:
        labels[lang]={k:v for p in sorted((ROOT/"locales"/lang).glob("*.ftl"))
                      for k,v in re.findall(r"^([\w-]+)[ \t]*=[ \t]*(.*)$",p.read_text(),re.M)}
    hits=[]
    enums=[]
    uses=set()
    for p in sorted(CLIENT.rglob("*.rs")):
        path=p.relative_to(CLIENT)
        if "shot" in path.parts or path.stem in {"tests","test_app","shot","ui","desk_actions"}:continue
        src=p.read_text()
        uses.update(re.findall(r'"([a-z][\w-]*)"',src))
        enum_names = re.findall(r"\benum (\w*(?:Action|Command)|Tool|MenuGroup) \{",src)
        if str(path)=="research/plan/editor.rs":
            enum_names += ["Page","Check"]
        for enum in enum_names:
            for name,args in variants(p,enum):
                enums.append((path,enum,name,args))
        func=""
        prev=0
        for m in EVENT.finditer(src):
            start=m.start()
            before=src[max(prev,start-550):start]
            f=FUNCTION.findall(src[prev:start])
            if f:func=f[-1]
            prev=m.end()
            ids=ID.findall(before)
            key=next((k for k in reversed(ids) if k in labels["ja"]),None)
            label=labels["ja"].get(key,"") or (ids[-1] if ids else "—")
            after=src[m.end():m.end()+350]
            next_event=EVENT.search(after)
            if next_event:after=after[:next_event.start()]
            calls=[a or b for a,b in HANDLER.findall(after) if (a or b) not in ("notify","update","listener","clone")]
            handle=calls[0] if calls else (ids[0] if ids else "—")
            line=src.count("\n",0,start)+1
            source=str(path.with_suffix(""))
            match=HANDLERS.get(handle)
            if (source,func) in {("research/view/organize","confirm_dissolve_plan"),("research/view/organize","group_header")} and "dissolve" in before:
                match="research_dissolve_review（解散は本人）"
            if source=="github/report" and handle=="check_account":
                match="github_report_dialog（送信は本人）"
            if source=="files_tab/reader/view" and handle=="edit":
                match="annotation_edit"
            if handle=="preview-close":
                match="files_close_preview"
            if handle=="scroll_body_line":
                match="preview_scroll_up / preview_scroll_down"
            if handle=="open_report":
                match="github_report_dialog"
            if source=="files_tab/view" and func=="measure_width":
                match="内部（幅の計測）"
            if source=="files_tab/view" and func=="view_menu":
                match="files_column / files_width（書体は本人）"
            if not match and not HUMAN.search(handle):
                match=CONTROLS.get(source+"."+func,CONTROLS.get(source))
            hits.append((path,line,func,m[1],handle,label,match))
    routes=[(enum,n,a) for path,enum in [(PROTO/"lib.rs","Request"),(PROTO/"research_desk.rs","ResearchAction")] for n,a in variants(path,enum)]
    used=sorted((labels["ja"].keys()|labels["en"].keys()) & uses)
    rows=["# 画面と通信の索引","",
          "これは [操作対応表](mcp-matrix.md) の監査用索引。操作数と検出箇所数を分ける。同じ操作にボタン・右クリック・キーがある場合や、同じハンドラが複数の選択肢を生成する場合がある。",
          "候補は近傍の識別子と呼出先から抽出した。関連ツールがあっても全分岐の動作保証には含めない。本人は入力や判断を人に残す箇所。手動は独立した MCP 操作のない画面操作。内部は表示や同期。対応先は近傍の処理または同じ画面への入口を示す。個別画面試験のない候補は未検証。",
          "制限として動的な表示名、別クレートの入力部品内部、ドラッグ途中や OS イベント、委譲先での分岐は完全には列挙できない。行の追加や変更は差分検査の対象。", "",
          "## ショートカット",""]+table("キー 対応先")
    rows += [row(a,b) for a,b in SHORTCUTS]
    rows += ["",f"## クライアントの列挙型 {len(enums)} 項目",""]+table("ファイル 型 項目 名前付き引数 判定")
    for path,enum,name,args in enums:
        known = ENUM_MAP.get(path.stem if enum=="Action" else enum,{})
        rows.append(row(path,enum,name,args,known.get(name,"本人" if HUMAN.search(name) else "未照合")))
    rows += ["",f"## 画面のイベント登録 {len(hits)} 箇所",""]+table("ソース 関数 イベント 近傍の処理 表示・識別子候補 関連操作・未対応候補")
    for path,line,func,event,handle,label,match in hits:
        rows.append(row(f"[{path}:{line}](../crates/fuzukue/src/client/{path}#L{line})",func,event,handle,label,
                        match or ("本人" if HUMAN.search(handle) else "未照合")))
    rows += ["",f"## プロトコルの要求 {len(routes)} 項目","",
             "内部の購読・認証・転送も含む。通信要求をそのまま MCP で実行する機能は設けない。関連操作は上位の画面やデータの入口に限る。",""]+table("型 要求 名前付き引数 関連操作・未対応候補")
    for enum,name,args in routes:
        rows.append(row(enum,name,args,ROUTES.get(name,"本人" if HUMAN.search(name) else "未照合")))
    rows += ["",f"## クライアントで参照した翻訳キー {len(used)} 件","",
             "日本語と英語の静的キーを照合。表示専用の文言や警告も含む。複数行の文言は先頭行のみ。",""]+table("キー 日本語 英語")
    rows += [row(key,labels["ja"].get(key,"欠落"),labels["en"].get(key,"欠落")) for key in used]
    return "\n".join(rows)+"\n"


if __name__=="__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("--check",action="store_true")
    parser.add_argument("--live-log", type=Path, help="Verify the combined desktop MCP trace")
    parser.add_argument("--without-yumark", action="store_true", help="Expect no external typesetting engine")
    args=parser.parse_args()
    check=args.check
    if args.without_yumark and not args.live_log:
        parser.error("--without-yumark requires --live-log")
    if args.live_log:
        log=args.live_log.read_text()
        expected={name for _,name,*_ in UI}
        blocked=set(re.findall(r"^(\w+) blocked$",log,re.M))
        accepted=set(re.findall(r"^(\w+) ok$",log,re.M)) & expected
        pending=set(re.findall(r"^(\w+) prompt$",log,re.M))
        documented=set(re.findall(r"^\| `(\w+)` .*型＋拒否＋受領",inventory(),re.M))
        if not args.without_yumark:
            documented |= YUMARK
        if (blocked != expected or accepted != documented or pending != PROMPTS
                or accepted & PROMPTS or " unexpected" in log or "Inspection failed " in log
                or "Scene failure " in log):
            raise SystemExit(f"Modal rejection mismatch {sorted(blocked ^ expected)}, "
                             f"receipt mismatch {sorted(accepted ^ documented)}, "
                             f"prompt mismatch {sorted(pending ^ PROMPTS)}")
        print(f"Verified {len(accepted)} positive receipts, {len(pending)} pending approvals "
              f"and {len(blocked)} rejections")
    for name,text in [("mcp-matrix",inventory()),("mcp-surfaces",surfaces())]:
        path=ROOT/"docs"/(name+".md")
        if check:
            if not path.exists() or path.read_text()!=text:raise SystemExit(f"{name} needs regeneration")
        else:path.write_text(text)
        print(name, re.findall(r"^## .*",text,re.M))

