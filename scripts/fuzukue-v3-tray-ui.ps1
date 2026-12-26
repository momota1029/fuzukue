#requires -Version 5.1
# Dot-source on the STA thread before creating any WinForms controls.
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
if (!('FuzukueTrayUi' -as [type])) {
    Add-Type -ReferencedAssemblies System.Drawing,System.Windows.Forms -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Windows.Forms;

public sealed class FuzukueTrayUi : IDisposable {
    [DllImport("user32.dll")] static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
    [DllImport("user32.dll")] static extern bool SetProcessDPIAware();
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern IntPtr FindWindow(string name, string title);
    [DllImport("user32.dll")] static extern IntPtr WindowFromPoint(Point point);
    [DllImport("user32.dll")] static extern int GetDpiForWindow(IntPtr window);
    [DllImport("user32.dll")] static extern int GetSystemMetricsForDpi(int metric, int dpi);
    [DllImport("user32.dll")] static extern bool DestroyIcon(IntPtr icon);

    public static void EnableDpi() {
        // Windows PowerShell can already have a process-wide DPI setting.
        // Override just the UI thread, preferring per-monitor v2 over v1.
        try {
            if (SetThreadDpiAwarenessContext(new IntPtr(-4)) == IntPtr.Zero)
                SetThreadDpiAwarenessContext(new IntPtr(-3));
        } catch (EntryPointNotFoundException) { SetProcessDPIAware(); }
    }

    static int Dpi(IntPtr window) {
        try {
            int dpi = GetDpiForWindow(window);
            if (dpi > 0) return dpi;
        } catch (EntryPointNotFoundException) {}
        using (var g = Graphics.FromHwnd(IntPtr.Zero)) return (int)g.DpiX;
    }

    static int Scale(int value, int dpi) { return (value * dpi + 48) / 96; }

    static int IconSize(int dpi) {
        try {
            int size = GetSystemMetricsForDpi(49, dpi); // SM_CXSMICON
            if (size > 0) return size;
        } catch (EntryPointNotFoundException) {}
        return Scale(16, dpi);
    }

    static Bitmap Book(Color color, int size) {
        var image = new Bitmap(size, size);
        using (var g = Graphics.FromImage(image))
        using (var fill = new SolidBrush(color))
        using (var pen = new Pen(Color.White, 2.2f)) {
            g.SmoothingMode = SmoothingMode.AntiAlias;
            g.PixelOffsetMode = PixelOffsetMode.HighQuality;
            g.ScaleTransform(size / 32f, size / 32f);
            g.FillEllipse(fill, 0, 0, 32, 32);
            g.DrawLines(pen, new Point[] {
                new Point(16, 11), new Point(11, 9), new Point(6, 9), new Point(6, 22),
                new Point(11, 22), new Point(16, 24), new Point(21, 22), new Point(26, 22),
                new Point(26, 9), new Point(21, 9), new Point(16, 11), new Point(16, 24)
            });
        }
        return image;
    }

    readonly NotifyIcon tray;
    readonly ContextMenuStrip menu;
    readonly ToolStripItem headline;
    Font regular, bold;
    int menuDpi, trayDpi;
    Color color;

    public FuzukueTrayUi(NotifyIcon tray, ContextMenuStrip menu, ToolStripItem headline) {
        this.tray = tray;
        this.menu = menu;
        this.headline = headline;
        menu.ForeColor = Color.FromArgb(27, 45, 54);
        menu.Opening += Opening;
        tray.ContextMenuStrip = menu;
    }

    // The overflow popup and the primary taskbar can be on different displays.
    void Opening(object sender, CancelEventArgs e) {
        Layout(Dpi(WindowFromPoint(Cursor.Position)), false);
    }

    void Layout(int dpi, bool recolor) {
        if (menuDpi == dpi && !recolor) return;
        menu.SuspendLayout();
        try {
            if (menuDpi != dpi) {
                Font old = regular, oldBold = bold;
                regular = new Font("Meiryo UI", 10f * dpi / 72, FontStyle.Regular, GraphicsUnit.Pixel);
                bold = new Font(regular, FontStyle.Bold);
                menu.Font = regular;
                headline.Font = bold;
                if (old != null) { old.Dispose(); oldBold.Dispose(); }
                int side = Scale(16, dpi);
                menu.ImageScalingSize = new Size(side, side);
                var padding = new Padding(Scale(3, dpi), Scale(4, dpi), Scale(6, dpi), Scale(4, dpi));
                foreach (ToolStripItem item in menu.Items) {
                    item.ForeColor = menu.ForeColor;
                    item.Padding = padding;
                }
                menuDpi = dpi;
            }
            var prior = headline.Image;
            headline.Image = Book(color, menu.ImageScalingSize.Width);
            if (prior != null) prior.Dispose();
        } finally { menu.ResumeLayout(true); }
    }

    public void Refresh(string htmlColor) {
        int dpi = Dpi(FindWindow("Shell_TrayWnd", null));
        Color next = ColorTranslator.FromHtml(htmlColor);
        bool recolor = color != next;
        if (trayDpi == dpi && !recolor) return;
        using (var image = Book(next, IconSize(dpi))) {
            IntPtr handle = image.GetHicon();
            try {
                Icon prior = tray.Icon;
                using (var icon = Icon.FromHandle(handle)) tray.Icon = (Icon)icon.Clone();
                if (prior != null) prior.Dispose();
            } finally { DestroyIcon(handle); }
        }
        color = next;
        trayDpi = dpi;
        Layout(menu.Visible ? menuDpi : dpi, recolor);
    }

    public void Snapshot(string path, int dpi) {
        if (dpi == 0) dpi = trayDpi;
        if (dpi < 96 || dpi > 768) throw new ArgumentOutOfRangeException("dpi");
        Layout(dpi, false);
        menu.CreateControl();
        menu.Size = menu.GetPreferredSize(Size.Empty);
        using (var bitmap = new Bitmap(menu.Width, menu.Height, PixelFormat.Format24bppRgb)) {
            menu.DrawToBitmap(bitmap, new Rectangle(Point.Empty, menu.Size));
            bitmap.Save(path, ImageFormat.Png);
        }
    }

    public void Dispose() {
        menu.Opening -= Opening;
        tray.ContextMenuStrip = null;
        var icon = tray.Icon;
        tray.Icon = null;
        if (icon != null) icon.Dispose();
        var image = headline.Image;
        headline.Image = null;
        if (image != null) image.Dispose();
        headline.Font = null;
        menu.Font = null;
        if (bold != null) bold.Dispose();
        if (regular != null) regular.Dispose();
    }
}
'@
}
[FuzukueTrayUi]::EnableDpi()
[Windows.Forms.Application]::EnableVisualStyles()

function New-FuzukueTrayUi(
    [Windows.Forms.NotifyIcon]$Tray,
    [Windows.Forms.ContextMenuStrip]$Menu,
    [Windows.Forms.ToolStripItem]$Headline
) {
    [FuzukueTrayUi]::new($Tray, $Menu, $Headline)
}
