using Avalonia;
using DaVinchi.Desktop.Services;
using System;
using System.Threading.Tasks;

namespace DaVinchi.Desktop;

class Program
{
    private static void LogUnhandled(object? sender, UnhandledExceptionEventArgs e)
    {
        // Last line of defence: record what killed the process instead of
        // vanishing without a trace.
        try { DebugLog.Write("FATAL", "Unhandled exception", e.ExceptionObject as Exception); } catch { }
    }

    private static void LogUnobserved(object? sender, UnobservedTaskExceptionEventArgs e)
    {
        try { DebugLog.Write("ERROR", "Unobserved task exception", e.Exception); } catch { }
        e.SetObserved();
    }

    // Initialization code. Don't use any Avalonia, third-party APIs or any
    // SynchronizationContext-reliant code before AppMain is called: things aren't initialized
    // yet and stuff might break.
    [STAThread]
    public static void Main(string[] args)
    {
        AppDomain.CurrentDomain.UnhandledException += LogUnhandled;
        TaskScheduler.UnobservedTaskException += LogUnobserved;
        BuildAvaloniaApp().StartWithClassicDesktopLifetime(args);
    }

    // Avalonia configuration, don't remove; also used by visual designer.
    public static AppBuilder BuildAvaloniaApp()
        => AppBuilder.Configure<App>()
            .UsePlatformDetect()
#if DEBUG
            .WithDeveloperTools()
#endif
            .WithInterFont()
            .LogToTrace();
}
