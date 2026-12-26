// Built with the Windows .NET Framework compiler (C# 5).
using System;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.IO.Compression;
using System.Security.Cryptography;
using System.Text;
using System.Threading;

namespace FuzukueSetup
{
    public static partial class Installer
    {
        private static Stream Resource(string name)
        {
            Stream stream = typeof(Installer).Assembly.GetManifestResourceStream(name);
            if (stream == null) throw new InvalidDataException(name);
            return stream;
        }

        private static string[] Metadata()
        {
            using (var reader = new StreamReader(Resource("Fuzukue.txt"), Encoding.ASCII))
                return new[] { reader.ReadLine(), reader.ReadLine() };
        }

        private static string LocalData
        {
            get
            {
                string path = Environment.GetEnvironmentVariable("LOCALAPPDATA");
                if (String.IsNullOrEmpty(path) || !Path.IsPathRooted(path))
                    throw new InvalidOperationException("LOCALAPPDATA");
                return Path.GetFullPath(path);
            }
        }

        private static string Destination
        {
            get { return Path.Combine(LocalData, "Programs", "Fuzukue-v3"); }
        }

        private static string Entry
        {
            get { return Path.Combine(Destination, "Start.exe"); }
        }

        private static void Extract(string folder, Action<string> progress)
        {
            if (progress != null) progress("verify");
            using (var payload = Resource("Fuzukue.zip"))
            using (var hash = SHA256.Create())
            {
                string actual = BitConverter.ToString(hash.ComputeHash(payload)).Replace("-", "").ToLowerInvariant();
                if (Metadata()[0] != "FUZUKUE_SETUP_ZIP_SHA256=" + actual)
                    throw new InvalidDataException("ZIP SHA-256");

                if (progress != null) progress("extract");
                payload.Position = 0;
                using (var zip = new ZipArchive(payload, ZipArchiveMode.Read))
                {
                    string prefix = Path.Combine(folder, "Fuzukue-v3") + Path.DirectorySeparatorChar;
                    foreach (var item in zip.Entries)
                    {
                        string relative = item.FullName.Replace('/', '\\');
                        string full = Path.GetFullPath(Path.Combine(folder, relative));
                        if (relative.Contains(":") || Path.IsPathRooted(relative) ||
                            !full.StartsWith(prefix, StringComparison.OrdinalIgnoreCase))
                            throw new InvalidDataException(relative);
                        if (relative.EndsWith("\\"))
                        {
                            Directory.CreateDirectory(full);
                            continue;
                        }
                        Directory.CreateDirectory(Path.GetDirectoryName(full));
                        item.ExtractToFile(full);
                    }
                }
            }
        }

        private static void CheckRunning()
        {
            string root = Destination + Path.DirectorySeparatorChar;
            foreach (string name in new[] { "Start", "fuzukue-v3-client", "fuzukue-v3-server" })
            {
                foreach (var process in Process.GetProcessesByName(name))
                {
                    using (process)
                    {
                        string path;
                        try { path = process.MainModule.FileName; }
                        catch (InvalidOperationException) { continue; }
                        catch (System.ComponentModel.Win32Exception) { continue; }
                        if (path.StartsWith(root, StringComparison.OrdinalIgnoreCase))
                            throw new IOException("FUZUKUE_RUNNING");
                    }
                }
            }
        }

        // Share the updater's manifest, rollback and shortcut handling.
        private static void Apply(string source, bool addPath, string shortcutDirectory)
        {
            string args = "-NoLogo -NoProfile -NonInteractive -File .\\Install.ps1";
            if (!addPath) args += " -NoPath";
            if (shortcutDirectory != null)
            {
                if (shortcutDirectory.Contains("\"")) throw new ArgumentException("shortcutDirectory");
                args += " -ShortcutDirectory \"" + shortcutDirectory.TrimEnd('\\') + "\"";
            }
            var info = new ProcessStartInfo
            {
                FileName = Path.Combine(Environment.SystemDirectory, @"WindowsPowerShell\v1.0\powershell.exe"),
                WorkingDirectory = source, Arguments = args,
                UseShellExecute = false, CreateNoWindow = true,
                RedirectStandardOutput = true, RedirectStandardError = true,
                StandardErrorEncoding = Encoding.GetEncoding(CultureInfo.CurrentCulture.TextInfo.OEMCodePage)
            };
            using (var process = Process.Start(info))
            {
                var error = process.StandardError.ReadToEndAsync();
                process.StandardOutput.ReadToEnd();
                process.WaitForExit();
                if (process.ExitCode != 0) throw new InvalidOperationException(error.Result.Trim());
            }
            if (!File.Exists(Entry) || !File.Exists(Path.Combine(Destination, ".fuzukue-v3.manifest")))
                throw new FileNotFoundException(Entry);
        }

        public static void Install(bool addPath, string shortcutDirectory, Action<string> progress)
        {
            using (var mutex = new Mutex(false, @"Local\Fuzukue-v3-Setup"))
            {
                try
                {
                    if (!mutex.WaitOne(0)) throw new IOException("SETUP_RUNNING");
                }
                catch (AbandonedMutexException) { }
                try
                {
                    CheckRunning();
                    string scratch = Path.Combine(LocalData, "Temp", "Fuzukue-" + Guid.NewGuid().ToString("N"));
                    Directory.CreateDirectory(scratch);
                    try
                    {
                        Extract(scratch, progress);
                        CheckRunning();
                        if (progress != null) progress("install");
                        Apply(Path.Combine(scratch, "Fuzukue-v3"), addPath, shortcutDirectory);
                    }
                    finally { Directory.Delete(scratch, true); }
                }
                finally { mutex.ReleaseMutex(); }
            }
        }
    }
}
