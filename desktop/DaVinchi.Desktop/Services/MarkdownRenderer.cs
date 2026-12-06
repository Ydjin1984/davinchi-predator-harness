using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Documents;
using Avalonia.Layout;
using Avalonia.Media;
using System;
using System.Collections.Generic;
using System.Linq;
using System.Text.RegularExpressions;

namespace DaVinchi.Desktop.Services;

/// <summary>
/// Small, dependency-free Markdown renderer for chat messages: headings, lists,
/// fenced code with basic syntax colouring, tables and inline emphasis.
/// </summary>
public static class MarkdownRenderer
{
    private static readonly Regex InlinePattern = new(@"(\*\*[^*]+\*\*|\x60[^\x60]+\x60)", RegexOptions.Compiled);
    private static readonly Regex CodeToken = new(@"(//[^\n]*|#[^\n]*|\b(?:fn|let|mut|pub|struct|enum|impl|trait|use|mod|if|else|match|for|while|loop|return|async|await|const|static|void|int|string|bool|class|public|private|protected|namespace|using|var|new|def|import|from|True|False|None|function|export|interface|type|package|func|go|defer|nil|true|false|null)\b|\b\d+(?:\.\d+)?\b)", RegexOptions.Compiled);

    public static Control Build(string markdown)
    {
        var panel = new StackPanel { Spacing = 4 };
        var lines = (markdown ?? "").Replace("\r\n", "\n").Split('\n');
        for (var i = 0; i < lines.Length;)
        {
            var line = lines[i];
            if (line.TrimStart().StartsWith("\x60\x60\x60"))
            {
                var lang = line.Trim().Trim('\x60').Trim();
                var code = new List<string>();
                i++;
                while (i < lines.Length && !lines[i].TrimStart().StartsWith("\x60\x60\x60"))
                {
                    code.Add(lines[i]);
                    i++;
                }
                if (i < lines.Length) i++;
                panel.Children.Add(CodeBlock(string.Join("\n", code), lang));
                continue;
            }
            if (line.TrimStart().StartsWith("|") && i + 1 < lines.Length && IsTableSeparator(lines[i + 1]))
            {
                var rows = new List<string[]>();
                while (i < lines.Length && lines[i].TrimStart().StartsWith("|"))
                {
                    if (!IsTableSeparator(lines[i]))
                        rows.Add(ParseRow(lines[i]));
                    i++;
                }
                panel.Children.Add(Table(rows));
                continue;
            }
            if (string.IsNullOrWhiteSpace(line))
            {
                i++;
                continue;
            }
            if (line.StartsWith("#"))
            {
                var level = line.TakeWhile(c => c == '#').Count();
                var text = line.TrimStart('#').Trim();
                panel.Children.Add(new SelectableTextBlock
                {
                    Text = text,
                    FontSize = level <= 2 ? 18 : 15,
                    FontWeight = FontWeight.SemiBold,
                    Margin = new Thickness(0, 6, 0, 2),
                    TextWrapping = TextWrapping.Wrap
                });
                i++;
                continue;
            }
            if (line.TrimStart().StartsWith("- ") || line.TrimStart().StartsWith("* "))
            {
                panel.Children.Add(Bullet(line.TrimStart()[2..], "•"));
                i++;
                continue;
            }
            var numbered = Regex.Match(line.TrimStart(), @"^(\d+)\.\s+(.*)$");
            if (numbered.Success)
            {
                panel.Children.Add(Bullet(numbered.Groups[2].Value, numbered.Groups[1].Value + "."));
                i++;
                continue;
            }
            if (line.Trim() is "---" or "***")
            {
                panel.Children.Add(new Border { Height = 1, Background = Brush.Parse("#242C39"), Margin = new Thickness(0, 6) });
                i++;
                continue;
            }
            panel.Children.Add(Paragraph(line));
            i++;
        }
        if (panel.Children.Count == 0)
            panel.Children.Add(new SelectableTextBlock { Text = markdown ?? "", TextWrapping = TextWrapping.Wrap });
        return panel;
    }

    private static bool IsTableSeparator(string line)
    {
        var t = line.Trim();
        return t.StartsWith("|") && t.Replace("|", "").Replace("-", "").Replace(":", "").Trim().Length == 0;
    }

    private static string[] ParseRow(string line)
    {
        var t = line.Trim();
        if (t.StartsWith("|")) t = t[1..];
        if (t.EndsWith("|")) t = t[..^1];
        return t.Split('|').Select(x => x.Trim()).ToArray();
    }

    private static Control Table(List<string[]> rows)
    {
        if (rows.Count == 0) return new TextBlock();
        var cols = rows.Max(r => r.Length);
        var grid = new Grid { Margin = new Thickness(0, 4) };
        for (var c = 0; c < cols; c++)
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        for (var r = 0; r < rows.Count; r++)
            grid.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        for (var r = 0; r < rows.Count; r++)
        {
            for (var c = 0; c < cols; c++)
            {
                var text = c < rows[r].Length ? rows[r][c] : "";
                var cell = new Border
                {
                    BorderBrush = Brush.Parse("#242C39"),
                    BorderThickness = new Thickness(0, 0, 1, 1),
                    Padding = new Thickness(8, 5),
                    Child = new SelectableTextBlock
                    {
                        Text = text,
                        FontSize = 12,
                        FontWeight = r == 0 ? FontWeight.SemiBold : FontWeight.Normal,
                        TextWrapping = TextWrapping.Wrap
                    }
                };
                Grid.SetRow(cell, r);
                Grid.SetColumn(cell, c);
                grid.Children.Add(cell);
            }
        }
        return new Border
        {
            BorderBrush = Brush.Parse("#242C39"),
            BorderThickness = new Thickness(1, 1, 0, 0),
            CornerRadius = new CornerRadius(6),
            Child = grid
        };
    }

    private static Control Bullet(string text, string marker)
    {
        var grid = new Grid { ColumnDefinitions = new ColumnDefinitions("18,*"), Margin = new Thickness(0, 1) };
        grid.Children.Add(new TextBlock { Text = marker, Foreground = Brush.Parse("#8D97AA"), FontSize = 13 });
        var body = InlineText(text);
        Grid.SetColumn(body, 1);
        grid.Children.Add(body);
        return grid;
    }

    private static Control Paragraph(string text)
    {
        return InlineText(text);
    }

    private static TextBlock InlineText(string text)
    {
        var tb = new SelectableTextBlock { TextWrapping = TextWrapping.Wrap, FontSize = 13, LineHeight = 20 };
        var pos = 0;
        foreach (Match m in InlinePattern.Matches(text))
        {
            if (m.Index > pos) tb.Inlines!.Add(new Run(text[pos..m.Index]));
            var token = m.Value;
            if (token.StartsWith("**"))
                tb.Inlines!.Add(new Run(token[2..^2]) { FontWeight = FontWeight.SemiBold });
            else
                tb.Inlines!.Add(new Run(token[1..^1]) { FontFamily = new FontFamily("Cascadia Mono, Consolas"), Foreground = Brush.Parse("#F0B67F") });
            pos = m.Index + m.Length;
        }
        if (pos < text.Length) tb.Inlines!.Add(new Run(text[pos..]));
        return tb;
    }

    private static Control CodeBlock(string code, string lang)
    {
        var text = new SelectableTextBlock
        {
            FontFamily = new FontFamily("Cascadia Mono, Consolas"),
            FontSize = 12,
            TextWrapping = TextWrapping.NoWrap,
            Foreground = Brush.Parse("#D6DEEB")
        };
        var pos = 0;
        foreach (Match m in CodeToken.Matches(code))
        {
            if (m.Index > pos) text.Inlines!.Add(new Run(code[pos..m.Index]));
            var token = m.Value;
            var color = token.StartsWith("//") || token.StartsWith("#")
                ? "#6A737D"
                : token.StartsWith("\"") || token.StartsWith("'")
                    ? "#A5D6A7"
                    : char.IsDigit(token[0])
                        ? "#F0B67F"
                        : "#C792EA";
            text.Inlines!.Add(new Run(token) { Foreground = Brush.Parse(color) });
            pos = m.Index + m.Length;
        }
        if (pos < code.Length) text.Inlines!.Add(new Run(code[pos..]));
        var header = new TextBlock { Text = string.IsNullOrWhiteSpace(lang) ? "code" : lang, FontSize = 10, Foreground = Brush.Parse("#8D97AA"), Margin = new Thickness(0, 0, 0, 6) };
        var stack = new StackPanel { Spacing = 0 };
        stack.Children.Add(header);
        stack.Children.Add(new ScrollViewer { Content = text, HorizontalScrollBarVisibility = Avalonia.Controls.Primitives.ScrollBarVisibility.Auto });
        return new Border
        {
            Background = Brush.Parse("#0A0E13"),
            BorderBrush = Brush.Parse("#223044"),
            BorderThickness = new Thickness(1),
            CornerRadius = new CornerRadius(8),
            Padding = new Thickness(10, 8),
            Margin = new Thickness(0, 4),
            Child = stack
        };
    }
}