using System.Runtime.InteropServices;

namespace RustyPreview;

internal sealed class RecallShortcut : IDisposable
{
    private const int Id = 0x5243;
    private readonly nint hwnd;
    private readonly SubclassProc callback;
    private readonly Action<nint> show;

    internal RecallShortcut(nint hwnd, Action<nint> show)
    {
        this.hwnd = hwnd;
        this.show = show;
        callback = OnMessage;
        if (!SetWindowSubclass(hwnd, callback, Id, 0)) throw new InvalidOperationException("Could not attach the shortcut.");
        if (RegisterHotKey(hwnd, Id, 0x4003, 'V')) return;
        RemoveWindowSubclass(hwnd, callback, Id);
        throw new InvalidOperationException("Ctrl+Alt+V is unavailable. Check other applications using it.");
    }

    private nint OnMessage(nint window, uint message, nuint wp, nint lp, nuint id, nuint data)
    {
        if (message != 0x0312 || wp != Id) return DefSubclassProc(window, message, wp, lp);
        var previous = GetForegroundWindow();
        SetForegroundWindow(window);
        show(previous);
        return 0;
    }

    public void Dispose()
    {
        UnregisterHotKey(hwnd, Id);
        RemoveWindowSubclass(hwnd, callback, Id);
    }

    private delegate nint SubclassProc(nint hwnd, uint message, nuint wp, nint lp, nuint id, nuint data);
    [DllImport("comctl32.dll")] private static extern bool SetWindowSubclass(nint hwnd, SubclassProc callback, nuint id, nuint data);
    [DllImport("comctl32.dll")] private static extern bool RemoveWindowSubclass(nint hwnd, SubclassProc callback, nuint id);
    [DllImport("comctl32.dll")] private static extern nint DefSubclassProc(nint hwnd, uint msg, nuint wp, nint lp);
    [DllImport("user32.dll")] private static extern bool RegisterHotKey(nint hwnd, int id, uint modifiers, uint key);
    [DllImport("user32.dll")] private static extern bool UnregisterHotKey(nint hwnd, int id);
    [DllImport("user32.dll")] private static extern nint GetForegroundWindow();
    [DllImport("user32.dll")] private static extern bool SetForegroundWindow(nint hwnd);
}
