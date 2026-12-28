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

    public static bool OwnsPortableWindow(IntPtr hwnd, Process exactProcess)
    {
        uint owner;
        SafeProcessHandle process = exactProcess.SafeHandle;
        return !process.IsInvalid && !process.IsClosed && !exactProcess.HasExited
            && hwnd != IntPtr.Zero && GetAncestor(hwnd, 2) == hwnd
            && GetWindowThreadProcessId(hwnd, out owner) != 0 && owner == (uint)exactProcess.Id
            && !exactProcess.HasExited;
    }

    public static bool ClosePortableSetupWindow(IntPtr hwnd, Process exactProcess) =>
        OwnsPortableWindow(hwnd, exactProcess) && PostMessageW(hwnd, 0x10, UIntPtr.Zero, IntPtr.Zero);

    // Diagnostic only: observe a direct child of the exact visible Main, never
    // the whole process list. The fixture checks the parent/role predicate a
    // second time with both process handles live, before sending WM_CLOSE.
    [DllImport("kernel32.dll")]
    private static extern SafeProcessHandle OpenProcess(uint access, bool inherit, uint pid);
    [DllImport("kernel32.dll")]
    private static extern uint WaitForSingleObject(SafeProcessHandle process, uint milliseconds);
    [DllImport("kernel32.dll")]
    private static extern bool GetProcessTimes(SafeProcessHandle process, out long created, out long exited,
        out long kernel, out long user);

    public static bool LivePortableObservation(SafeProcessHandle process) =>
        process != null && !process.IsInvalid && !process.IsClosed && WaitForSingleObject(process, 0) == 258;

    // Windows creation time and the pre-query UTC fence are both FILETIME.
    // Reject ties and a PID recycled between the locator query and OpenProcess.
    public static bool PortableGenerationPrecedesQuery(long main, long child, long beforeQuery) =>
        main > 0 && child > main && child < beforeQuery;

    public static SafeProcessHandle HoldPortableObservation(Process main, uint pid, string image, long beforeQuery)
    {
        if (pid == 0 || pid == main.Id || main.HasExited) return null;
        // SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION. No file handle,
        // module listing, remote memory, child control or inherited handle.
        var process = OpenProcess(0x101000, false, pid);
        try {
            if (!LivePortableObservation(process)
                || ObservePortableOuterImage(process, pid, image) != "outer-image-verified"
                || !GetProcessTimes(main.SafeHandle, out long owner, out _, out _, out _)
                || !GetProcessTimes(process, out long child, out _, out _, out _)
                || !PortableGenerationPrecedesQuery(owner, child, beforeQuery) || main.HasExited) return null;
            var retained = process;
            process = null;
            return retained;
        } finally { process?.Dispose(); }
    }

    // ExecWait returns after the inner exits. The stock outer's RMDir runs
    // before the outer exits. Neither time is the actual image delete attempt.
    public static string PortableExitOrder(long inner, long outer, long handler)
    {
        if (inner > 0 && outer > inner && handler > 0) {
            if (handler < inner) return "wrapper-extraction-electron-image-handler-before-inner";
            if (handler > outer) return "wrapper-extraction-electron-image-handler-after-outer";
            if (handler > inner && handler < outer) return "wrapper-extraction-electron-image-handler-between-exits";
        }
        return "wrapper-extraction-electron-image";
    }

    public static string ObservePortableExitOrder(SafeProcessHandle inner, SafeProcessHandle outer, SafeProcessHandle handler)
    {
        if (WaitForSingleObject(inner, 0) == 0 && WaitForSingleObject(outer, 0) == 0) {
            if (LivePortableObservation(handler)) return "wrapper-extraction-electron-image-handler-still-live";
            if (WaitForSingleObject(handler, 0) == 0
                && GetProcessTimes(inner, out _, out long first, out _, out _)
                && GetProcessTimes(outer, out _, out long last, out _, out _)
                && GetProcessTimes(handler, out _, out long exit, out _, out _))
                return PortableExitOrder(first, last, exit);
        }
        return "wrapper-extraction-electron-image";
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

    // Failure-only snapshot, never a deletion check or an identity claim about
    // the former extraction. No directory handle lives across the real drain.
    private const string Unclassified = "wrapper-extraction-retirement";
    [StructLayout(LayoutKind.Sequential)]
    private struct NativeName { public ushort Length, Capacity; public IntPtr Buffer; }
    [StructLayout(LayoutKind.Sequential)]
    private struct ObjectAttributes {
        public uint Size;
        public IntPtr Root, Name;
        public uint Flags;
        public IntPtr Security, Quality;
    }
    [StructLayout(LayoutKind.Sequential)]
    private struct IoStatus { public IntPtr Status; public UIntPtr Bytes; }
    [StructLayout(LayoutKind.Sequential)]
    private struct AttributeTag { public FileAttributes Attributes; public uint Tag; }

    // One FILE_DIRECTORY_INFORMATION record (64-byte header + up to 255
    // UTF-16 units). Compare names in this buffer only; never open a child.
    private const int EntrySize = 576;
    [StructLayout(LayoutKind.Explicit, Size = EntrySize)]
    private struct DirectoryEntry {
        [FieldOffset(0)] public uint Next;
        [FieldOffset(56)] public FileAttributes Attributes;
        [FieldOffset(60)] public uint NameBytes;
    }

    [DllImport("kernel32.dll", ExactSpelling = true, CharSet = CharSet.Unicode)]
    private static extern uint QueryDosDeviceW(string drive, StringBuilder target, int capacity);
    [DllImport("kernel32.dll")]
    private static extern bool GetFileInformationByHandleEx(SafeFileHandle file, int level, out AttributeTag tag, uint bytes);
    [DllImport("ntdll.dll")]
    private static extern uint NtOpenFile(out SafeFileHandle file, uint access, ref ObjectAttributes attributes,
        out IoStatus status, uint share, uint options);
    [DllImport("ntdll.dll")]
    private static extern uint NtQueryDirectoryFile(SafeFileHandle file, IntPtr evt, IntPtr apc, IntPtr context,
        out IoStatus status, out DirectoryEntry entry, uint length, int kind, byte single, IntPtr filter, byte restart);

    public static string ObservePortableResidue(string ownedTemp, string extracted)
    {
        if (!OperatingSystem.IsWindows() || String.IsNullOrEmpty(ownedTemp) || String.IsNullOrEmpty(extracted)
            || ownedTemp.Length < 4 || extracted.Length > 1024 || !char.IsAsciiLetter(ownedTemp[0])
            || ownedTemp[1] != ':' || ownedTemp[2] != '\\'
            || !extracted.StartsWith(ownedTemp + "\\", StringComparison.Ordinal)) return Unclassified;
        var parts = extracted.Split('\\');
        if (parts.Length > 32) return Unclassified;
        var invalid = Path.GetInvalidFileNameChars();
        for (int i = 1; i < parts.Length; ++i)
            if (parts[i].Length == 0 || parts[i].Length > 255 || parts[i].IndexOfAny(invalid) >= 0
                || parts[i].EndsWith('.') || parts[i].EndsWith(' ')) return Unclassified;

        // Resolve the drive once; reject SUBST and network/device aliases.
        var target = new StringBuilder(1024);
        if (QueryDosDeviceW(parts[0], target, target.Capacity) == 0) return Unclassified;
        string volume = target.ToString();
        const string prefix = @"\Device\HarddiskVolume";
        if (!volume.StartsWith(prefix, StringComparison.Ordinal) || volume.Length == prefix.Length) return Unclassified;
        for (int i = prefix.Length; i < volume.Length; ++i)
            if (!char.IsAsciiDigit(volume[i])) return Unclassified;
        parts[0] = volume + "\\";
        var pins = new SafeFileHandle[parts.Length];
        try
        {
            // Open exactly one component relative to its checked, retained
            // parent. Never follow a redirect or re-open a prefix by path.
            for (int i = 0; i < parts.Length; ++i)
            {
                var chars = GCHandle.Alloc(parts[i], GCHandleType.Pinned);
                GCHandle name = default;
                try
                {
                    ushort bytes = checked((ushort)(2 * parts[i].Length));
                    name = GCHandle.Alloc(new NativeName { Length = bytes, Capacity = bytes,
                        Buffer = chars.AddrOfPinnedObject() }, GCHandleType.Pinned);
                    var attributes = new ObjectAttributes {
                        Size = (uint)Marshal.SizeOf<ObjectAttributes>(), Name = name.AddrOfPinnedObject(),
                        Root = i == 0 ? IntPtr.Zero : pins[i - 1].DangerousGetHandle(),
                        Flags = 0x1040 // OBJ_DONT_REPARSE | OBJ_CASE_INSENSITIVE
                    };
                    // Synchronous directory, OPEN_REPARSE_POINT; traverse
                    // ancestors, list only the leaf. Never share DELETE.
                    uint access = 0x100080u | (i == parts.Length - 1 ? 1u : 0x20u);
                    if (NtOpenFile(out pins[i], access, ref attributes, out _, 3, 0x200021) != 0
                        || pins[i].IsInvalid || !GetFileInformationByHandleEx(pins[i], 9, out AttributeTag tag, 8)
                        || (tag.Attributes & (FileAttributes.Directory | FileAttributes.ReparsePoint))
                            != FileAttributes.Directory) return Unclassified;
                }
                finally { if (name.IsAllocated) name.Free(); chars.Free(); }
            }
            return ObservePortableEntries(pins[parts.Length - 1]);
        }
        finally { for (int i = pins.Length - 1; i >= 0; --i) pins[i]?.Dispose(); }
    }

    private static string ObservePortableEntries(SafeFileHandle directory)
    {
        string result = Unclassified;
        bool launcher = false, electron = false, wer = false, module = false, data = false;
        for (int i = 0; i < 18; ++i) // bounded sample including "." and ".."
        {
            uint status = NtQueryDirectoryFile(directory, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero,
                out IoStatus io, out DirectoryEntry entry, EntrySize, 1, 1, IntPtr.Zero, 0);
            if (status == 0x80000006) // STATUS_NO_MORE_FILES, not just end of buffer
            {
                if (result == Unclassified) return "wrapper-extraction-empty-root";
                break;
            }
            ulong bytes = io.Bytes.ToUInt64();
            if (status != 0 || bytes < 66 || bytes > EntrySize || entry.Next != 0 || entry.NameBytes < 2
                || (entry.NameBytes & 1) != 0 || entry.NameBytes > bytes - 64) return Unclassified;
            // FILE_DIRECTORY_INFORMATION is length-delimited, not NUL-terminated.
            // Only exact ordinal matches for public package names can refine the
            // category. No strings made from the buffer, no suffix or path rules.
            var record = MemoryMarshal.AsBytes(MemoryMarshal.CreateReadOnlySpan(ref entry, 1));
            var name = MemoryMarshal.Cast<byte, char>(record.Slice(64, (int)entry.NameBytes));
            if (name is "." or "..") continue;
            if ((entry.Attributes & FileAttributes.ReparsePoint) != 0) return "wrapper-extraction-reparse-entry";
            if ((entry.Attributes & FileAttributes.Directory) != 0) {
                if (result == Unclassified) result = "wrapper-extraction-child-directory";
            } else {
                if ((entry.Attributes & FileAttributes.ReadOnly) != 0) return "wrapper-extraction-readonly-file";
                result = "wrapper-extraction-file-entry";
                if (name is "Rel.AI MCP.exe") launcher = true;
                else if (name is "Rel.AI MCP Portable Electron.exe") electron = true;
                else if (name is "electron_wer.dll") wer = true;
                else if (name is "d3dcompiler_47.dll" or "dxcompiler.dll" or "ffmpeg.dll"
                    or "vk_swiftshader.dll" or "vulkan-1.dll") module = true;
                else if (name is "chrome_100_percent.pak" or "chrome_200_percent.pak" or "resources.pak"
                    or "icudtl.dat" or "snapshot_blob.bin" or "v8_context_snapshot.bin") data = true;
            }
        }
        // Report only presence within the bounded sample, not completeness,
        // file identity, lock ownership or the reason a deletion failed.
        if (launcher && electron) return "wrapper-extraction-both-images";
        if (launcher) return "wrapper-extraction-launcher-image";
        if (electron) return "wrapper-extraction-electron-image";
        if (wer) return "wrapper-extraction-wer-module";
        if (module) return "wrapper-extraction-runtime-module";
        if (data) return "wrapper-extraction-runtime-data";
        return result;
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
