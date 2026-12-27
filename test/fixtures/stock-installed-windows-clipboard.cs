// First-party stock NSIS fixture only. The owning verifier requires a disposable
// Windows runner and refuses a nonempty Clipboard before seeding it.
using System;
using System.Diagnostics;
using System.IO;
using System.IO.Pipes;
using System.Security.AccessControl;
using System.Security.Principal;
using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Win32.SafeHandles;

public static class RelaiStockInstalledClipboard
{
    private const uint Unicode = 13;
    [StructLayout(LayoutKind.Sequential)]
    private struct FileId { public ulong Volume, Low, High; }
    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool GetFileInformationByHandleEx(SafeFileHandle file, int level, out FileId id, uint bytes);
    [DllImport("kernel32.dll")]
    private static extern void SetLastError(uint code);
    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern IntPtr GlobalAlloc(uint flags, UIntPtr bytes);
    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern IntPtr GlobalLock(IntPtr block);
    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool GlobalUnlock(IntPtr block);
    [DllImport("kernel32.dll")]
    private static extern UIntPtr GlobalSize(IntPtr block);
    [DllImport("kernel32.dll")]
    private static extern IntPtr GlobalFree(IntPtr block);
    [DllImport("user32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
    private static extern IntPtr CreateWindowExW(uint ex, string klass, string name, uint style,
        int x, int y, int w, int h, IntPtr parent, IntPtr menu, IntPtr instance, IntPtr param);
    [DllImport("user32.dll")]
    private static extern bool DestroyWindow(IntPtr window);
    [DllImport("user32.dll")]
    private static extern bool OpenClipboard(IntPtr window);
    [DllImport("user32.dll")]
    private static extern bool CloseClipboard();
    [DllImport("user32.dll")]
    private static extern bool EmptyClipboard();
    [DllImport("user32.dll", SetLastError = true)]
    private static extern uint EnumClipboardFormats(uint format);
    [DllImport("user32.dll")]
    private static extern IntPtr GetClipboardData(uint format);
    [DllImport("user32.dll")]
    private static extern IntPtr SetClipboardData(uint format, IntPtr block);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool GetNamedPipeClientProcessId(SafePipeHandle pipe, out uint client);
    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern uint GetProcessId(SafeProcessHandle process);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, ExactSpelling = true, SetLastError = true)]
    private static extern bool QueryFullProcessImageNameW(SafeProcessHandle process, uint flags, StringBuilder path, ref uint length);
    [DllImport("kernel32.dll")]
    private static extern IntPtr LocalFree(IntPtr memory);
    [DllImport("shell32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
    private static extern IntPtr CommandLineToArgvW(string command, out int count);

    // Process.Start can return before NSIS initializes its loader modules.
    // Observe the executable on the same held process handle, not its modules
    // or a reopened PID. Only a fixed result crosses the fixture boundary.
    public static string ObservePortableOuterImage(SafeProcessHandle process, uint expectedPid, string expectedPath)
    {
        if (process == null || process.IsInvalid || process.IsClosed || expectedPid == 0) return "outer-handle";
        uint pid = GetProcessId(process);
        if (pid == 0 && Marshal.GetLastWin32Error() == 5) return "outer-handle-access-denied";
        if (pid != expectedPid) return "outer-handle";
        if (String.IsNullOrEmpty(expectedPath) || !Path.IsPathFullyQualified(expectedPath)) return "outer-image-mismatch";
        var path = new StringBuilder(32768);
        uint length = (uint)path.Capacity;
        if (!QueryFullProcessImageNameW(process, 0 /* Win32 path */, path, ref length))
            return Marshal.GetLastWin32Error() == 5 ? "outer-image-access-denied" : "outer-image-unavailable";
        if (length == 0 || length >= (uint)path.Capacity || length != (uint)path.Length)
            return "outer-image-unavailable";
        return String.Equals(path.ToString(), expectedPath, StringComparison.OrdinalIgnoreCase)
            ? "outer-image-verified" : "outer-image-mismatch";
    }

    public static NamedPipeServerStream NewPortableObserver(string nonce)
    {
        if (nonce == null || nonce.Length != 32) throw new IOException("Invalid portable observer nonce.");
        foreach (char ch in nonce)
            if (!(ch >= '0' && ch <= '9') && !(ch >= 'a' && ch <= 'f'))
                throw new IOException("Invalid portable observer nonce.");
        if (!OperatingSystem.IsWindows()) throw new PlatformNotSupportedException();
        using (WindowsIdentity identity = WindowsIdentity.GetCurrent())
        {
            SecurityIdentifier sid = identity.User;
            if (sid == null) throw new IOException("Portable observer has no current-user SID.");
            var acl = new PipeSecurity();
            acl.SetAccessRuleProtection(true, false);
            acl.SetOwner(sid);
            acl.AddAccessRule(new PipeAccessRule(sid, PipeAccessRights.FullControl, AccessControlType.Allow));
            // Windows .NET maps maxNumberOfServerInstances=1 to
            // FILE_FLAG_FIRST_PIPE_INSTANCE. The handle is not inheritable.
            return NamedPipeServerStreamAcl.Create("relai-portable-observer-" + nonce, PipeDirection.In, 1,
                PipeTransmissionMode.Byte, PipeOptions.Asynchronous, 4096, 0, acl, HandleInheritability.None);
        }
    }

    public static bool IsPortableObserverPeer(NamedPipeServerStream stream, Process inner)
    {
        uint pid;
        SafeProcessHandle process = inner.SafeHandle;
        return !process.IsInvalid && !process.IsClosed && !inner.HasExited && stream.IsConnected
            && GetNamedPipeClientProcessId(stream.SafePipeHandle, out pid) && pid == (uint)inner.Id
            && !inner.HasExited;
    }

    [DllImport("user32.dll")]
    private static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint owner);
    [DllImport("user32.dll")]
    private static extern IntPtr GetAncestor(IntPtr hwnd, uint flags);
    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern bool PostMessageW(IntPtr hwnd, uint message, UIntPtr wparam, IntPtr lparam);

    public static bool ClosePortableSetupWindow(IntPtr hwnd, Process exactProcess)
    {
        uint owner;
        SafeProcessHandle process = exactProcess.SafeHandle;
        return !process.IsInvalid && !process.IsClosed && !exactProcess.HasExited
            && hwnd != IntPtr.Zero && GetAncestor(hwnd, 2) == hwnd
            && GetWindowThreadProcessId(hwnd, out owner) != 0 && owner == (uint)exactProcess.Id
            && !exactProcess.HasExited && PostMessageW(hwnd, 0x10, UIntPtr.Zero, IntPtr.Zero);
    }

    public static string[] ParsePortableCommand(string command)
    {
        if (String.IsNullOrEmpty(command) || command.Length > 8192) throw new IOException("Invalid portable command.");
        int count;
        IntPtr array = CommandLineToArgvW(command, out count);
        if (array == IntPtr.Zero) throw new IOException("Invalid portable command.");
        try
        {
            if (count < 1 || count > 16) throw new IOException("Invalid portable argument count.");
            var result = new string[count];
            for (int i = 0; i < count; ++i) result[i] = Marshal.PtrToStringUni(Marshal.ReadIntPtr(array, i * IntPtr.Size));
            return result;
        }
        finally { LocalFree(array); }
    }

    public static bool SameFile(FileStream first, FileStream second)
    {
        FileId a, b;
        uint size = (uint)Marshal.SizeOf(typeof(FileId));
        return GetFileInformationByHandleEx(first.SafeFileHandle, 18, out a, size)
            && GetFileInformationByHandleEx(second.SafeFileHandle, 18, out b, size)
            && (a.Volume != 0 || a.Low != 0 || a.High != 0)
            && a.Volume == b.Volume && a.Low == b.Low && a.High == b.High;
    }

    private static T WithClipboard<T>(Func<T> body)
    {
        // Opening against a private message-only HWND lets EmptyClipboard
        // retain a valid owner for SetClipboardData without showing a window.
        IntPtr window = CreateWindowExW(0, "STATIC", "", 0, 0, 0, 0, 0,
            new IntPtr(-3), IntPtr.Zero, IntPtr.Zero, IntPtr.Zero);
        if (window == IntPtr.Zero) throw new IOException("Clipboard fixture window unavailable.");
        bool opened = false;
        try
        {
            opened = OpenClipboard(window);
            if (!opened) throw new IOException("Disposable Clipboard unavailable.");
            return body();
        }
        finally
        {
            bool closed = !opened || CloseClipboard();
            bool destroyed = DestroyWindow(window);
            if (!closed || !destroyed) throw new IOException("Clipboard fixture window did not retire.");
        }
    }

    private static uint NextFormat(uint previous)
    {
        SetLastError(0);
        uint next = EnumClipboardFormats(previous);
        if (next == 0 && Marshal.GetLastWin32Error() != 0)
            throw new IOException("Clipboard format enumeration failed.");
        return next;
    }

    public static void Seed(string value)
    {
        if (String.IsNullOrEmpty(value) || value.Length > 128 || value.IndexOf('\0') >= 0)
            throw new IOException("Invalid Clipboard fixture seed.");
        byte[] bytes = Encoding.Unicode.GetBytes(value + "\0");
        WithClipboard(() =>
        {
            if (NextFormat(0) != 0) throw new IOException("Disposable Clipboard is not empty.");
            IntPtr block = GlobalAlloc(2, (UIntPtr)(uint)bytes.Length);
            if (block == IntPtr.Zero) throw new IOException("Clipboard seed allocation failed.");
            try
            {
                IntPtr ptr = GlobalLock(block);
                if (ptr == IntPtr.Zero) throw new IOException("Clipboard seed lock failed.");
                try { Marshal.Copy(bytes, 0, ptr, bytes.Length); }
                finally
                {
                    SetLastError(0);
                    if (!GlobalUnlock(block) && Marshal.GetLastWin32Error() != 0)
                        throw new IOException("Clipboard seed unlock failed.");
                }
                if (!EmptyClipboard() || SetClipboardData(Unicode, block) == IntPtr.Zero)
                    throw new IOException("Clipboard fixture seeding failed.");
                block = IntPtr.Zero; // ownership transferred to Windows
                return true;
            }
            finally { if (block != IntPtr.Zero) GlobalFree(block); }
        });
    }

    private static bool OwnsPayload(string first, string alternate)
    {
        bool present = false;
        int count = 0;
        // Only the explicit Unicode payload and Windows' standard synthesized
        // ANSI/OEM/locale formats may coexist with the fixture value.
        for (uint f = NextFormat(0); f != 0; f = NextFormat(f))
        {
            if (++count > 4 || (f != Unicode && f != 1 && f != 7 && f != 16)) return false;
            if (f == Unicode) present = true;
        }
        if (!present) return false;
        IntPtr block = GetClipboardData(Unicode);
        if (block == IntPtr.Zero) return false;
        ulong capacity = GlobalSize(block).ToUInt64();
        IntPtr ptr = GlobalLock(block);
        if (ptr == IntPtr.Zero) return false;
        try { return Matches(ptr, capacity, first) || Matches(ptr, capacity, alternate); }
        finally
        {
            SetLastError(0);
            if (!GlobalUnlock(block) && Marshal.GetLastWin32Error() != 0)
                throw new IOException("Clipboard fixture unlock failed.");
        }
    }

    private static bool Matches(IntPtr ptr, ulong capacity, string expected)
    {
        if (String.IsNullOrEmpty(expected) || expected.Length > 128 || capacity < (ulong)(2 * (expected.Length + 1)))
            return false;
        for (int i = 0; i < expected.Length; ++i)
            if ((ushort)Marshal.ReadInt16(ptr, 2 * i) != expected[i]) return false;
        return Marshal.ReadInt16(ptr, 2 * expected.Length) == 0;
    }

    public static bool ContainsOwnedValue(string expected)
    {
        return WithClipboard(() => OwnsPayload(expected, null));
    }

    public static bool ClearOwnedValue(string seed, string written)
    {
        return WithClipboard(() => OwnsPayload(seed, written) && EmptyClipboard());
    }

    // The parent owns this pipe. Admit a complete ASCII LF/CRLF line only.
    // Return null for physical EOF before any byte. No arbitrary line is logged.
    public static string ReadLauncherLine(Stream pipe, int milliseconds)
    {
        byte[] line = new byte[1024];
        byte[] one = new byte[1];
        Stopwatch timer = Stopwatch.StartNew();
        for (int length = 0; length < line.Length; ++length)
        {
            int left = milliseconds - (int)timer.ElapsedMilliseconds;
            if (left <= 0) throw new IOException("Launcher receipt deadline.");
            var read = pipe.ReadAsync(one, 0, 1);
            if (!read.Wait(left)) throw new IOException("Launcher receipt deadline.");
            if (read.Result == 0)
            {
                if (length == 0) return null;
                throw new IOException("Incomplete launcher receipt.");
            }
            if (one[0] == 10)
            {
                if (length != 0 && line[length - 1] == 13) length--;
                for (int i = 0; i < length; ++i)
                    if (line[i] < 32 || line[i] > 126) throw new IOException("Invalid launcher receipt byte.");
                return Encoding.ASCII.GetString(line, 0, length);
            }
            line[length] = one[0];
        }
        throw new IOException("Oversized launcher receipt.");
    }
}
