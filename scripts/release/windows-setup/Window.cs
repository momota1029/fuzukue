using System;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Markup;
using System.Windows.Media.Imaging;

[assembly: System.Reflection.AssemblyTitle("Fuzukue Setup")]
[assembly: System.Reflection.AssemblyProduct("Fuzukue v3")]

namespace FuzukueSetup
{
    public static partial class Installer
    {
        [STAThread]
        public static int Main()
        {
            string language = Environment.GetEnvironmentVariable("FUZUKUE_V3_LANGUAGE")
                ?? (CultureInfo.CurrentCulture.TwoLetterISOLanguageName == "ja" ? "ja" :
                    CultureInfo.CurrentUICulture.TwoLetterISOLanguageName);
            try
            {
                var app = new Application();
                return app.Run(Window(language));
            }
            catch (Exception ex)
            {
                MessageBox.Show(ex.Message, "Fuzukue Setup", MessageBoxButton.OK, MessageBoxImage.Error);
                return 1;
            }
        }

        private static string Reason(Exception ex, bool ja)
        {
            string detail = ex.Message;
            if (detail == "FUZUKUE_RUNNING")
                return ja ? "原稿を保存し、Fuzukue と使用中のサーバーを閉じてから再試行してください。"
                          : "Save your work and close Fuzukue and its server before retrying.";
            if (detail == "SETUP_RUNNING")
                return ja ? "別のセットアップが終わるまでお待ちください。" : "Another setup is running. Wait for it to finish.";
            if (ex is InvalidDataException)
                return ja ? "ファイルの内容を確認できません。配布ページからもう一度ダウンロードしてください。"
                          : "This installer is damaged. Download a new copy from the release page.";
            if (detail.Contains("PSSecurityException") || detail.Contains("UnauthorizedAccess"))
                return ja ? "Windows PowerShell がスクリプトを実行できません。この PC の実行ポリシーを確認してください。"
                          : "Windows PowerShell could not run the installation script. Check this PC's script policy.";
            if (detail.Contains("Assert-V3Install") || detail.Contains("上書きせず"))
                return ja ? "インストール先に追加または変更されたファイルがあります。必要なファイルを別の場所に保管し、内容を確認してください。"
                          : "The installation folder has been modified. Back up your files and review the folder before trying again.";
            if (detail.Length > 0) return detail.Split('\n')[0].Trim();
            return ja ? "インストール先と空き容量を確認してください。" : "Check the installation folder and available space.";
        }

        public static Window Window(string language, string shortcutDirectory = null)
        {
            bool ja = language.StartsWith("ja", StringComparison.OrdinalIgnoreCase);
            bool update = File.Exists(Entry);
            Window w;
            using (var xaml = Resource("Window.xaml")) w = (Window)XamlReader.Load(xaml);
            using (var ico = Resource("Fuzukue.ico"))
            {
                var icon = new IconBitmapDecoder(ico, BitmapCreateOptions.PreservePixelFormat, BitmapCacheOption.OnLoad);
                w.Icon = icon.Frames[icon.Frames.Count - 1];
                ((Image)w.FindName("Logo")).Source = w.Icon;
            }
            var title = (TextBlock)w.FindName("TitleText");
            var description = (TextBlock)w.FindName("Description");
            var terminal = (CheckBox)w.FindName("Terminal");
            var launch = (CheckBox)w.FindName("Launch");
            var primary = (Button)w.FindName("Primary");
            var cancel = (Button)w.FindName("Cancel");
            var choices = (StackPanel)w.FindName("Choices");
            var status = (StackPanel)w.FindName("Status");
            var step = (TextBlock)w.FindName("Step");
            var bar = (ProgressBar)w.FindName("Bar");
            w.Title = ja ? "Fuzukue セットアップ" : "Fuzukue Setup";
            ((TextBlock)w.FindName("Version")).Text = Metadata()[1];
            ((TextBlock)w.FindName("Location")).Text = ja ? "インストール先" : "Install location";
            ((TextBlock)w.FindName("PathText")).Text = Destination;
            title.Text = update ? (ja ? "Fuzukue を更新" : "Update Fuzukue")
                                : (ja ? "Fuzukue をインストール" : "Install Fuzukue");
            description.Text = update
                ? (ja ? "原稿、対話、設定はそのまま残ります。作業を保存し、アプリを閉じてから更新してください。"
                      : "Documents, chats and settings will be kept. Save your work and close the app before updating.")
                : (ja ? "このユーザーのスタートメニューに追加します。WSL を使うかどうかは、初回起動時に選べます。"
                      : "Adds Fuzukue to your Start menu. You can choose whether to use WSL when you first open the app.");
            terminal.Content = ja ? "ターミナルで fuzukue コマンドを使う（PATH に追加）"
                                  : "Add the fuzukue command to your PATH";
            launch.Content = ja ? "完了したら Fuzukue を開く" : "Open Fuzukue when finished";
            primary.Content = update ? (ja ? "更新" : "Update") : (ja ? "インストール" : "Install");
            cancel.Content = ja ? "キャンセル" : "Cancel";

            bool busy = false, done = false;
            w.Closing += (sender, e) => { e.Cancel = busy; };
            cancel.Click += (sender, e) => w.Close();
            primary.Click += async (sender, e) =>
            {
                if (busy) return;
                if (done) { w.Close(); return; }
                busy = true;
                cancel.IsEnabled = primary.IsEnabled = false;
                choices.Visibility = Visibility.Collapsed;
                status.Visibility = bar.Visibility = Visibility.Visible;
                bool addPath = terminal.IsChecked == true;
                try
                {
                    await Task.Run(() => Install(addPath, shortcutDirectory, stage => w.Dispatcher.Invoke(() =>
                    {
                        step.Text = stage == "verify" ? (ja ? "配布ファイルを確認中…" : "Checking the package…") :
                            stage == "extract" ? (ja ? "ファイルを展開中…" : "Unpacking files…") :
                            (ja ? "インストール中…" : "Installing…");
                    })));
                    done = true;
                }
                catch (Exception ex)
                {
                    status.Visibility = Visibility.Collapsed;
                    title.Text = ja ? "インストールできませんでした" : "Installation could not finish";
                    description.Text = Reason(ex, ja);
                    choices.Visibility = Visibility.Visible;
                    primary.Content = ja ? "再試行" : "Retry";
                }
                finally
                {
                    busy = false;
                    primary.IsEnabled = cancel.IsEnabled = true;
                }
                if (!done) return;
                if (launch.IsChecked == true)
                {
                    try
                    {
                        Process.Start(new ProcessStartInfo(Entry) { WorkingDirectory = Destination, UseShellExecute = true });
                        w.Close();
                        return;
                    }
                    catch (Exception ex) { MessageBox.Show(w, ex.Message, w.Title); }
                }
                status.Visibility = cancel.Visibility = Visibility.Collapsed;
                title.Text = ja ? "インストールが完了しました" : "Installation complete";
                description.Text = ja ? "スタートメニューの「Fuzukue v3」から開けます。" : "Open Fuzukue v3 from the Start menu.";
                primary.Content = ja ? "閉じる" : "Close";
            };
            return w;
        }
    }
}
