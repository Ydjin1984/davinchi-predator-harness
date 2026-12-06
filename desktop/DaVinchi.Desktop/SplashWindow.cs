using Avalonia;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Media.Imaging;
using Avalonia.Platform;
using System;

namespace DaVinchi.Desktop;

/// <summary>
/// Branded startup splash. Shown while the main window is constructed and the
/// runtime hand-off begins; the logo is the same asset used by the installer.
/// </summary>
public sealed class SplashWindow : Window
{
    public SplashWindow()
    {
        Title = "DaVinchi Predator Harness";
        Width = 560;
        Height = 680;
        CanResize = false;
        ShowInTaskbar = false;
        WindowDecorations = Avalonia.Controls.WindowDecorations.None;
        WindowStartupLocation = WindowStartupLocation.CenterScreen;
        Background = Brush.Parse("#07090C");
        Topmost = true;
        Icon = new WindowIcon(AssetLoader.Open(new Uri("avares://DaVinchi.Desktop/Assets/app.ico")));

        var logo = new Image
        {
            Source = new Bitmap(AssetLoader.Open(new Uri("avares://DaVinchi.Desktop/Assets/predator-logo.png"))),
            Stretch = Stretch.Uniform,
            Height = 470,
            Margin = new Thickness(34, 18, 34, 4),
        };

        var title = new TextBlock
        {
            Text = "DAVINCHI PREDATOR",
            FontSize = 22,
            FontWeight = FontWeight.Bold,
            LetterSpacing = 2.2,
            HorizontalAlignment = HorizontalAlignment.Center,
            Foreground = Brush.Parse("#F2F4F8"),
        };
        var subtitle = new TextBlock
        {
            Text = "HARNESS · NATIVE WINDOWS AI RUNTIME",
            FontSize = 10,
            LetterSpacing = 1.5,
            HorizontalAlignment = HorizontalAlignment.Center,
            Foreground = Brush.Parse("#E11D2E"),
        };
        var status = new TextBlock
        {
            Text = "ЗАПУСК RUNTIME…",
            FontSize = 10,
            HorizontalAlignment = HorizontalAlignment.Center,
            Foreground = Brush.Parse("#8D97AA"),
            Margin = new Thickness(0, 10, 0, 0),
        };
        var progress = new ProgressBar
        {
            IsIndeterminate = true,
            Height = 3,
            Width = 260,
            Margin = new Thickness(0, 10, 0, 0),
        };

        var stack = new StackPanel { Spacing = 4, VerticalAlignment = VerticalAlignment.Center };
        stack.Children.Add(logo);
        stack.Children.Add(title);
        stack.Children.Add(subtitle);
        stack.Children.Add(status);
        stack.Children.Add(progress);
        Content = stack;
    }
}
