using System;
using System.Diagnostics;
using System.Globalization;
using System.Runtime.InteropServices;
using System.Threading;
using System.Drawing;
using System.IO;
using System.Text;
using System.Windows.Forms;

// Disposable Windows CI-owned app. It never launches a shell, opens the
// browser, touches other windows, or reads arbitrary files.
internal static class RelaiNativeEffectsFixture
{
    [STAThread]
    private static int Main(string[] args)
    {
        if (args.Length == 4 && args[0] == "--capture-targets")
        {
            RelaiNativeCaptureFixture.Mark("compiled-entry");
            return RelaiNativeCaptureFixture.Run(args[1], args[2], args[3]);
        }
        if (args.Length != 3) return 1;
        RunEffects(args);
        return 0;
    }

    private static void RunEffects(string[] args)
    {
        string ready = args[0], trigger = args[1], state = args[2];
        Application.EnableVisualStyles();
        Application.SetCompatibleTextRenderingDefault(false);

        Form form = new Form();
        form.Text = "RelAI owned native effect fixture";
        form.Name = "RelaiNativeOwnedWindow";
        form.StartPosition = FormStartPosition.Manual;
        form.Location = new Point(80, 120);
        form.ClientSize = new Size(420, 260);
        form.FormBorderStyle = FormBorderStyle.FixedSingle;
        form.MaximizeBox = false;
        form.TopMost = true;
        form.BackColor = Color.FromArgb(220, 30, 40);

        TextBox editor = new TextBox();
        // Keep the initial wait target still. A focused TextBox blinks a
        // caret, and the later editor click must establish focus itself.
        editor.TabStop = false;
        editor.Name = "NativeEffectEditor";
        editor.AccessibleName = "NativeEffectEditor";
        editor.Location = new Point(24, 30);
        editor.Size = new Size(350, 35);
        editor.Text = "Initial native fixture";

        Button button = new Button();
        button.TabStop = false;
        button.Name = "NativeEffectButton";
        button.AccessibleName = "NativeEffectButton";
        button.Text = "NativeEffectButton";
        button.Location = new Point(24, 105);
        button.Size = new Size(175, 40);

        Label label = new Label();
        label.Name = "NativeEffectChange";
        label.AccessibleName = "NativeEffectChange";
        label.Text = "Stable native fixture";
        label.Location = new Point(24, 165);
        label.AutoSize = false;
        label.Size = new Size(350, 30);
        label.BackColor = Color.White;

        Panel marker = new Panel();
        marker.Location = new Point(350, 190);
        marker.Size = new Size(55, 55);
        marker.BackColor = Color.FromArgb(25, 40, 220);

        form.Controls.Add(editor);
        form.Controls.Add(button);
        form.Controls.Add(label);
        form.Controls.Add(marker);

        int clicks = 0;
        int changes = 0;
        button.Click += delegate { clicks++; };
        System.Windows.Forms.Timer heartbeat = new System.Windows.Forms.Timer();
        heartbeat.Interval = 100;
        heartbeat.Tick += delegate
        {
            try
            {
                if (File.Exists(trigger))
                {
                    File.Delete(trigger);
                    changes++;
                    label.Text = "Changed " + changes.ToString();
                    label.BackColor = Color.FromArgb(220, 210, 20);
                    label.Invalidate();
                    form.Invalidate();
                }
                // Only synthetic data from our own managed window.
                string snapshot = clicks.ToString() + "\n"
                    + changes.ToString() + "\n" + editor.Text + "\n";
                File.WriteAllText(state, snapshot, Encoding.UTF8);
            }
            catch (IOException) { /* a concurrent fixture reader; next tick updates */ }
        };
        form.Shown += delegate
        {
            form.Activate();
            form.ActiveControl = null;
            if (editor.Focused || button.Focused)
            {
                form.Close();
                return;
            }
            File.WriteAllText(ready, form.Handle.ToInt64().ToString(), Encoding.UTF8);
            heartbeat.Start();
        };
        form.FormClosed += delegate { heartbeat.Stop(); heartbeat.Dispose(); };
        Application.Run(form);
    }
}


// Installed Screenshot/Observe fixture. This uses the same compiled test
// executable as the input tests, but no script-time assembly loading,
// PowerShell OCR/capture helpers, self-UIA, or actual input on this path.
internal static class RelaiNativeCaptureFixture
{
    private const string Target = "RelAI synthetic target only";
    private const string Occluder = "RelAI synthetic occluder only";
    private const string Child = "TARGETCHILD";
    private const int Width = 320, Height = 180;

    [StructLayout(LayoutKind.Sequential)]
    private struct Rect { public int Left, Top, Right, Bottom; }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct MonitorInfo
    {
        public int Size;
        public Rect Monitor, Work;
        public uint Flags;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string Device;
    }

    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern bool GetWindowRect(IntPtr hwnd, out Rect rectangle);
    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint processId);
    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern IntPtr GetAncestor(IntPtr hwnd, uint flags);
    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern bool IsWindow(IntPtr hwnd);
    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern bool DestroyWindow(IntPtr hwnd);
    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern IntPtr WindowFromPoint(Point point);
    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern IntPtr MonitorFromWindow(IntPtr hwnd, uint flags);
    [DllImport("user32.dll", ExactSpelling = true, CharSet = CharSet.Unicode)]
    private static extern bool GetMonitorInfoW(IntPtr monitor, ref MonitorInfo info);
    [DllImport("user32.dll", ExactSpelling = true, CharSet = CharSet.Unicode)]
    private static extern IntPtr CreateWindowExW(uint ex, string kind, string title, uint style,
        int x, int y, int width, int height, IntPtr parent, IntPtr menu, IntPtr instance, IntPtr param);
    [DllImport("user32.dll", ExactSpelling = true, CharSet = CharSet.Unicode)]
    private static extern int GetClassNameW(IntPtr hwnd, StringBuilder buffer, int capacity);
    [DllImport("user32.dll", ExactSpelling = true, CharSet = CharSet.Unicode)]
    private static extern int GetWindowTextW(IntPtr hwnd, StringBuilder buffer, int capacity);
    [DllImport("kernel32.dll", ExactSpelling = true, CharSet = CharSet.Unicode)]
    private static extern IntPtr GetModuleHandleW(string module);

    internal static void Mark(string stage)
    {
        try { Console.Error.WriteLine("RELAI_OWNED_WINDOW_STARTUP_STAGE=" + stage); Console.Error.Flush(); }
        catch (IOException) { }
    }

    private static Form Window(string title, Point location, Color color, string marker, Font font)
    {
        var form = new Form {
            Text = title, StartPosition = FormStartPosition.Manual, Location = location,
            FormBorderStyle = FormBorderStyle.None, AutoScaleMode = AutoScaleMode.None,
            ClientSize = new Size(Width, Height), BackColor = color, TopMost = true
        };
        form.Paint += delegate(object source, PaintEventArgs paint) {
            paint.Graphics.FillRectangle(Brushes.White, 20, 20, 260, 50);
            paint.Graphics.DrawString(marker, font, Brushes.Black, 20, 20);
        };
        return form;
    }

    private static void Require(bool ok) { if (!ok) throw new InvalidOperationException(); }
    private static string Number(long value) { return value.ToString(CultureInfo.InvariantCulture); }
    private static string Hwnd(IntPtr value) { return Quote(Number(value.ToInt64())); }
    private static string Bool(bool value) { return value ? "true" : "false"; }

    private static string Quote(string value)
    {
        var text = new StringBuilder("\"");
        foreach (char c in value)
        {
            if (c == '"' || c == '\\') text.Append('\\').Append(c);
            else if (c < 32) text.Append("\\u").Append(((int)c).ToString("x4", CultureInfo.InvariantCulture));
            else text.Append(c);
        }
        return text.Append('"').ToString();
    }

    private static bool ReadableOwned(IntPtr hwnd, int pid)
    {
        uint actual;
        return hwnd != IntPtr.Zero && GetWindowThreadProcessId(hwnd, out actual) != 0 && actual == (uint)pid
            && IsWindow(hwnd) && IsWindowVisible(hwnd);
    }

    private static bool ExactChild(IntPtr hwnd, IntPtr root, int pid)
    {
        var kind = new StringBuilder(32);
        var caption = new StringBuilder(32);
        return ReadableOwned(hwnd, pid) && hwnd != root
            && GetAncestor(hwnd, 1) == root && GetAncestor(hwnd, 2) == root
            && GetClassNameW(hwnd, kind, kind.Capacity) > 0
            && String.Equals(kind.ToString(), "BUTTON", StringComparison.OrdinalIgnoreCase)
            && GetWindowTextW(hwnd, caption, caption.Capacity) == Child.Length
            && caption.ToString() == Child;
    }

    private static bool SameRect(Rect a, Rect b)
    {
        return a.Left == b.Left && a.Top == b.Top && a.Right == b.Right && a.Bottom == b.Bottom;
    }

    private static string Removal(IntPtr hwnd, bool removed)
    {
        return "{\"windowId\":" + Hwnd(hwnd) + ",\"destroyed\":" + Bool(removed) + "}";
    }

    internal static int Run(string output, string ready, string stop)
    {
        Form target = null, occluder = null;
        Font font = null;
        IntPtr targetHandle = IntPtr.Zero, occluderHandle = IntPtr.Zero, childHandle = IntPtr.Zero;
        IntPtr priorDpi = IntPtr.Zero;
        string failure = null, stage = "target";
        int pid = 0;
        try
        {
            Mark("target-form");
            priorDpi = SetThreadDpiAwarenessContext(new IntPtr(-4));
            Require(priorDpi != IntPtr.Zero);
            using (Process process = Process.GetCurrentProcess())
            {
                pid = process.Id;
                var area = Screen.PrimaryScreen.WorkingArea;
                var origin = new Point(area.Left + 40, area.Top + 80);
                font = new Font("Arial", 28, FontStyle.Bold);
                target = Window(Target, origin, Color.FromArgb(210, 20, 30), "APPONLY", font);
                var marker = new Panel { Size = new Size(64, 64), Location = new Point(256, 116),
                    BackColor = Color.FromArgb(25, 40, 220) };
                target.Controls.Add(marker);
                Mark("target-show");
                target.Show();
                Application.DoEvents();
                targetHandle = target.Handle;
                Require(ReadableOwned(targetHandle, pid) && GetAncestor(targetHandle, 2) == targetHandle);

                Mark("child-hwnd");
                stage = "child-identity";
                childHandle = CreateWindowExW(0, "BUTTON", Child, 0x50000000,
                    20, 116, 125, 40, targetHandle, IntPtr.Zero, GetModuleHandleW(null), IntPtr.Zero);
                Require(ExactChild(childHandle, targetHandle, pid));

                Mark("occluder");
                stage = "occluder";
                occluder = Window(Occluder, origin, Color.FromArgb(20, 210, 30), "OTHERONLY", font);
                occluder.Show();
                Application.DoEvents();
                occluderHandle = occluder.Handle;
                Require(occluderHandle != targetHandle && ReadableOwned(occluderHandle, pid)
                    && GetAncestor(occluderHandle, 2) == occluderHandle);

                Mark("target-paint");
                target.Refresh();
                occluder.Refresh();
                Application.DoEvents();

                Mark("child-bounds");
                stage = "child-bounds";
                Rect root, child, other;
                Require(GetWindowRect(targetHandle, out root));
                Require(GetWindowRect(childHandle, out child));
                Require(GetWindowRect(occluderHandle, out other));
                Require(SameRect(root, other) && root.Right - root.Left == Width && root.Bottom - root.Top == Height
                    && child.Left == root.Left + 20 && child.Top == root.Top + 116
                    && child.Right - child.Left == 125 && child.Bottom - child.Top == 40);
                Require(GetAncestor(WindowFromPoint(new Point(root.Left + 160, root.Top + 90)), 2) == occluderHandle);
                Require(ExactChild(childHandle, targetHandle, pid));

                var display = new MonitorInfo { Size = Marshal.SizeOf(typeof(MonitorInfo)) };
                Require(GetMonitorInfoW(MonitorFromWindow(targetHandle, 0), ref display)
                    && !String.IsNullOrEmpty(display.Device));
                stage = "publish";
                Mark("ready-write");
                var record = "{\"windowId\":" + Hwnd(targetHandle)
                    + ",\"processId\":" + Number(pid)
                    + ",\"processStartedAt\":" + Quote(Number(process.StartTime.ToUniversalTime().Ticks))
                    + ",\"executablePath\":" + Quote(process.MainModule.FileName)
                    + ",\"app\":" + Quote(process.ProcessName) + ",\"title\":" + Quote(Target)
                    + ",\"occluderWindowId\":" + Hwnd(occluderHandle) + ",\"displayId\":" + Quote(display.Device)
                    + ",\"originX\":" + Number(root.Left - display.Monitor.Left)
                    + ",\"originY\":" + Number(root.Top - display.Monitor.Top)
                    + ",\"childWindowId\":" + Hwnd(childHandle)
                    + ",\"childBounds\":{\"x\":20,\"y\":116,\"width\":125,\"height\":40},\"legacyBaseline\":false}";
                string pending = ready + ".tmp";
                File.WriteAllText(pending, record, new UTF8Encoding(false));
                Mark("ready-rename");
                File.Move(pending, ready);
                Mark("ready-published");

                stage = "window-loop";
                var life = Stopwatch.StartNew();
                while (!File.Exists(stop))
                {
                    Require(life.ElapsedMilliseconds < 18000);
                    Application.DoEvents();
                    Thread.Sleep(10);
                }
            }
        }
        catch (Exception) { failure = stage; }
        finally
        {
            bool childGone = childHandle != IntPtr.Zero && ExactChild(childHandle, targetHandle, pid)
                && DestroyWindow(childHandle) && !IsWindow(childHandle);
            if (occluder != null) { occluder.Close(); occluder.Dispose(); }
            if (target != null) { target.Close(); target.Dispose(); }
            if (font != null) font.Dispose();
            if (priorDpi != IntPtr.Zero) SetThreadDpiAwarenessContext(priorDpi);
            bool targetGone = targetHandle != IntPtr.Zero && !IsWindow(targetHandle);
            bool occluderGone = occluderHandle != IntPtr.Zero && !IsWindow(occluderHandle);
            if (!childGone || !targetGone || !occluderGone) failure = failure ?? stage;
            File.WriteAllText(output, "{\"cleanup\":[" + Removal(targetHandle, targetGone)
                + "," + Removal(occluderHandle, occluderGone) + "],\"childCleanup\":" + Removal(childHandle, childGone)
                + (failure == null ? "" : ",\"failureStage\":" + Quote(failure)) + "}", new UTF8Encoding(false));
        }
        return failure == null ? 0 : 1;
    }
}
