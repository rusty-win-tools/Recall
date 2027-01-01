using System.Text.Json;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Documents;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using Windows.ApplicationModel.DataTransfer;
using Windows.Storage.Pickers;
using Windows.Storage.Streams;
using Windows.System;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private sealed record Clip(ulong Id, ulong Revision, string Title, string Kind, bool Pinned, DateTimeOffset At)
    {
        internal object Reference => new { id = Id, revision = Revision };
        internal bool IsText => Kind is "Snippet" or "Text";
    }

    private readonly TextBox searchClips = new() { PlaceholderText = "Search titles, text and paths", MaxLength = 512 };
    private readonly ComboBox clipFilter = new() { MinWidth = 108 };
    private readonly ClipWorkspace library = new(), composer = new();
    private ListView history => library.List;
    private ListView ordered => composer.List;
    private StackPanel detail => library.Preview;
    private StackPanel combined => composer.Preview;
    private readonly ComboBox separator = new() { Header = "Between items", HorizontalAlignment = HorizontalAlignment.Stretch };
    private readonly ComboBox destination = new() { Header = "Paste format", HorizontalAlignment = HorizontalAlignment.Stretch };
    private readonly ComboBox retention = new() { Header = "Unpinned history", ItemsSource = new[] { "1 day", "7 days", "30 days" } };
    private readonly TextBlock libraryCount = Caption("Opening encrypted library…");
    private readonly TextBlock sessionState = Caption("Capture off");
    private readonly TextBlock privacyState = Hint("");
    private readonly TextBlock pickCount = Caption("");
    private Button? captureToggle;
    private readonly DispatcherTimer refreshTimer = new();
    private readonly DispatcherTimer searchTimer = new() { Interval = TimeSpan.FromMilliseconds(200) };
    private readonly Dictionary<ulong, Clip> clips = [];
    private readonly List<ulong> picks = [];
    private string[] formats = [];
    private int revision, detailTicket, composeTicket, days, activeChanges;
    private bool updating, watching, polling;
    private string? suggested;
    private RecallShortcut? shortcut;
    private readonly CheckBox suggestFormat = new()
    {
        Content = new TextBlock { Text = "Suggest a format from the previous app", TextWrapping = TextWrapping.Wrap }
    };

    private sealed class ClipWorkspace
    {
        internal readonly ListView List = new();
        internal readonly StackPanel Preview = new() { Spacing = 10 };
        private readonly Border body = new();
        private readonly ScrollViewer inspector = new();
        private Grid? split;

        internal ScrollViewer Build(FrameworkElement controls)
        {
            var results = Card(List);
            results.Padding = new Thickness(5);
            inspector.Content = Preview;
            var preview = Card(inspector);
            const double breakpoint = 680;
            split = RustyUi.Pair(results, preview, breakpoint, .83);
            body.Child = split;
            var page = new ScrollViewer
            {
                Content = new StackPanel { Spacing = 12, Children = { controls, body } }
            };
            void Resize()
            {
                bool wide = page.ActualWidth >= breakpoint;
                double remaining = Math.Max(240, page.ActualHeight - controls.ActualHeight - 12);
                results.Height = wide ? remaining : Math.Clamp(remaining * .45, 180, 300);
                preview.Height = wide ? remaining : double.NaN;
            }
            page.SizeChanged += (_, _) => Resize();
            controls.SizeChanged += (_, _) => Resize();
            Resize();
            return page;
        }

        internal void Show(FrameworkElement? empty = null)
        {
            if (body.Child != (empty ?? split)) body.Child = empty ?? split;
            if (inspector.VerticalOffset > 0) inspector.ChangeView(null, 0, null, true);
        }
    }

    private static TextBlock Paragraph(string text) => new()
    {
        Text = text, TextWrapping = TextWrapping.Wrap, IsTextSelectionEnabled = true
    };

    private static TextBlock Hint(string text)
    {
        var hint = Caption(text);
        hint.TextWrapping = TextWrapping.Wrap;
        return hint;
    }

    private void BuildPages()
    {
        CanClosePreviewAsync = () => Task.FromResult(activeChanges == 0);
        ReceivePathsAsync = ReviewPathsAsync;
        Root.AllowDrop = true;
        Root.DragOver += (_, e) =>
        {
            if (!hostDialog && e.DataView.Contains(StandardDataFormats.StorageItems)) e.AcceptedOperation = DataPackageOperation.Copy;
        };
        Root.Drop += async (_, e) =>
        {
            if (hostDialog || !e.DataView.Contains(StandardDataFormats.StorageItems)) return;
            var deferral = e.GetDeferral();
            try
            {
                await GuardAsync(async () => await ReviewPathsAsync((await e.DataView.GetStorageItemsAsync()).Select(i => i.Path).ToArray()));
            }
            finally { deferral.Complete(); }
        };
        AutomationProperties.SetName(searchClips, "Search clipboard library");
        AutomationProperties.SetName(clipFilter, "Filter items");
        AutomationProperties.SetName(history, "Saved clips and snippets");
        AutomationProperties.SetName(ordered, "Compose order");
        ToolTipService.SetToolTip(searchClips, "Search titles, text and paths (Ctrl+F)");
        clipFilter.ItemsSource = new[] { "All", "Pinned", "Snippet", "Text", "Image", "Files" };
        clipFilter.SelectedIndex = 0;
        var searchRow = new Grid { ColumnSpacing = 8 };
        searchRow.ColumnDefinitions.Add(new());
        searchRow.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        Grid.SetColumn(clipFilter, 1);
        searchRow.Children.Add(searchClips);
        searchRow.Children.Add(clipFilter);
        var addPaths = RustyUi.Toolbar(ActionButton("Add files…", ChoosePathsAsync), ActionButton("Add folder…", async () =>
        {
            if (await OpenFolderAsync() is string folder) await ReviewPathsAsync([folder]);
        }));
        addPaths.HorizontalAlignment = HorizontalAlignment.Right;
        var libraryTools = new StackPanel
        {
            Spacing = 6, Children = {
                RustyUi.Pair(searchRow, addPaths, 620, 1.6),
                RustyUi.Toolbar(libraryCount, Hint("Drop files or folders to save their paths only."))
            }
        };
        sessionState.VerticalAlignment = VerticalAlignment.Center;
        AddPage("Library", "\uE77F", library.Build(libraryTools), () => ReloadAsync(), RustyUi.Toolbar(sessionState,
            ActionButton("Privacy", () => { GoTo(2); return Task.CompletedTask; }),
            ActionButton("New snippet", () => EditAsync(null), true)));

        Button OrderButton(string label, string shortcut, int offset)
        {
            var button = new Button { Content = label };
            ToolTipService.SetToolTip(button, $"{label} ({shortcut})");
            button.Click += async (_, _) => await GuardAsync(() => MovePickAsync(offset));
            return button;
        }
        var up = OrderButton("Move up", "Alt+Up", -1);
        var down = OrderButton("Move down", "Alt+Down", 1);
        var remove = OrderButton("Remove", "Delete", 0);
        var clear = ActionButton("Clear selection", () => { picks.Clear(); return ShowPicksAsync(); });
        var orderTools = new StackPanel
        {
            Spacing = 6, Children = { pickCount, RustyUi.Toolbar(up, down, remove) }
        };
        var composeTools = RustyUi.Pair(orderTools, RustyUi.Pair(separator, destination, 330), 680, .83);
        void UpdateOrderTools()
        {
            composeTools.Visibility = clear.Visibility = ShowIf(picks.Count > 0);
            up.IsEnabled = ordered.SelectedIndex > 0;
            remove.IsEnabled = ordered.SelectedIndex >= 0;
            down.IsEnabled = remove.IsEnabled && ordered.SelectedIndex < picks.Count - 1;
        }
        ordered.SelectionChanged += (_, _) => UpdateOrderTools();
        UpdateOrderTools();
        AddPage("Compose", "\uE8C8", composer.Build(composeTools), () => ReloadAsync(), RustyUi.Toolbar(
            ActionButton("Add from library", () => { GoTo(0); return Task.CompletedTask; }), clear));

        captureToggle = ActionButton("Enable capture", ChangeCaptureAsync, true);
        var enableKey = ActionButton("Enable Ctrl+Alt+V", ToggleShortcutAsync);
        shortcutButton = enableKey;
        var capture = Card(new StackPanel
        {
            Spacing = 10, Children = {
                Heading("Clipboard capture"), privacyState,
                Paragraph("Capture starts off each session. When enabled, Recall saves new text, images and file paths while the window is open."),
                Hint("Windows history exclusions are respected, but not every app marks sensitive copies. Pause before copying private information."),
                captureToggle
            }
        });
        var keyboard = Card(new StackPanel
        {
            Spacing = 10, Children = {
                Heading("Return to Recall"),
                Paragraph("Register Ctrl+Alt+V for this session only. The shortcut does not enable clipboard capture."),
                suggestFormat,
                Hint("Suggestions check only the previous app’s executable name when you press the shortcut, never titles or documents."),
                enableKey
            }
        });
        var storage = new StackPanel
        {
            Spacing = 8, Children = {
                Heading("Local library"),
                Paragraph("Windows DPAPI protects items for your account, separately from classic Recall. The library holds up to 200 items or 64 MiB."),
                Hint("Oldest unpinned history expires first. Pins and snippets stay.")
            }
        };
        var expiry = new StackPanel
        {
            Spacing = 10, Children = { retention, RustyUi.Toolbar(
                ActionButton("Apply retention", ApplyDaysAsync), ActionButton("Clear unpinned history", ClearHistoryAsync)) }
        };
        var privacy = new StackPanel
        {
            Spacing = 12, Children = { RustyUi.Pair(capture, keyboard, 700), Card(RustyUi.Pair(storage, expiry, 660)) }
        };
        AddPage("Privacy", "\uE72E", new ScrollViewer { Content = privacy }, async () =>
        {
            await ReloadAsync();
            retention.SelectedIndex = Array.IndexOf(new[] { 1, 7, 30 }, days);
        });

        searchTimer.Tick += async (_, _) =>
        {
            searchTimer.Stop();
            await GuardAsync(() => ReloadAsync());
        };
        searchClips.TextChanged += (_, _) =>
        {
            if (updating) return;
            searchTimer.Stop();
            searchTimer.Start();
        };
        clipFilter.SelectionChanged += async (_, _) => { if (!updating) await GuardAsync(() => ReloadAsync()); };
        history.SelectionChanged += async (_, _) => { if (!updating) await GuardAsync(ShowClipAsync); };
        history.DoubleTapped += async (_, _) => { if (SelectedClip is { } clip) await GuardAsync(() => CopyAsync(clip)); };
        history.KeyDown += async (_, args) =>
        {
            if (args.Key != VirtualKey.Enter || SelectedClip is not { } clip ||
                Microsoft.UI.Input.InputKeyboardSource.GetKeyStateForCurrentThread(VirtualKey.Control).HasFlag(Windows.UI.Core.CoreVirtualKeyStates.Down)) return;
            args.Handled = true;
            await GuardAsync(() => CopyAsync(clip));
        };
        AddAccelerator(VirtualKey.F, VirtualKeyModifiers.Control, FocusSearch);
        AddAccelerator(VirtualKey.J, VirtualKeyModifiers.Control, () => GoTo(hostIndex == 1 ? 0 : 1));
        AddAccelerator(VirtualKey.Space, VirtualKeyModifiers.Control, async () =>
        {
            if (hostIndex == 0 && SelectedClip is { IsText: true } clip) await GuardAsync(() => TogglePickAsync(clip));
        });
        AddAccelerator(VirtualKey.Enter, VirtualKeyModifiers.Control, async () => await GuardAsync(async () =>
        {
            if (hostIndex == 0 && SelectedClip is { IsText: true } clip)
                await SmartPasteAsync([clip.Reference], "None", suggested);
            else if (hostIndex == 1 && picks.Count > 0 && separator.SelectedItem is string between)
                await SmartPasteAsync(picks.Select(id => clips[id].Reference).ToArray(), between, destination.SelectedItem as string);
        }));
        AddAccelerator(VirtualKey.Enter, VirtualKeyModifiers.Control | VirtualKeyModifiers.Shift, async () =>
        {
            if (hostIndex == 1 && picks.Count > 0 && separator.SelectedItem is string between)
                await GuardAsync(() => CopyTextAsync(picks.Select(id => clips[id].Reference).ToArray(), between, "Original"));
        });
        AddAccelerator(VirtualKey.Up, VirtualKeyModifiers.Menu, async () => { if (hostIndex == 1) await GuardAsync(() => MovePickAsync(-1)); });
        AddAccelerator(VirtualKey.Down, VirtualKeyModifiers.Menu, async () => { if (hostIndex == 1) await GuardAsync(() => MovePickAsync(1)); });
        AddAccelerator(VirtualKey.Escape, VirtualKeyModifiers.None, () => { if (hostIndex == 1) GoTo(0); else searchClips.Text = ""; });
        ordered.KeyDown += async (_, e) =>
        {
            if (e.Key != VirtualKey.Delete) return;
            e.Handled = true;
            await GuardAsync(() => MovePickAsync(0));
        };
        searchClips.KeyDown += (_, e) =>
        {
            if (e.Key is not (VirtualKey.Down or VirtualKey.Up) || history.Items.Count == 0) return;
            e.Handled = true;
            history.SelectedIndex = Math.Clamp(history.SelectedIndex + (e.Key == VirtualKey.Up ? -1 : 1), 0, history.Items.Count - 1);
            history.ScrollIntoView(history.SelectedItem);
        };
        separator.SelectionChanged += async (_, _) => { if (!updating) await GuardAsync(PreviewPicksAsync); };
        destination.SelectionChanged += async (_, _) => { if (!updating) await GuardAsync(PreviewPicksAsync); };
        refreshTimer.Tick += async (_, _) =>
        {
            if (polling) return;
            polling = true;
            try
            {
                await GuardAsync(async () =>
                {
                    if ((await CallAsync(new { op = "poll" })).GetBoolean()) await ReloadAsync();
                });
            }
            finally { polling = false; }
        };
    }

    private Clip? SelectedClip => (history.SelectedItem as ListViewItem)?.Tag as Clip;

    private Button? shortcutButton;

    private void FocusSearch()
    {
        if (hostIndex != 0) GoTo(0);
        searchClips.Focus(FocusState.Keyboard);
        searchClips.SelectAll();
    }

    private async Task ToggleShortcutAsync()
    {
        if (shortcut == null)
        {
            if (!await ConfirmAsync("Enable Ctrl+Alt+V?", "Use this system shortcut to return to Recall until it closes.", "Enable once")) return;
            shortcut = new RecallShortcut(Hwnd, previous => DispatcherQueue.TryEnqueue(async () =>
            {
                if (shortcut == null || hostClosing || hostDialog) return;
                if (AppWindow.Presenter is Microsoft.UI.Windowing.OverlappedPresenter presenter && presenter.State == Microsoft.UI.Windowing.OverlappedPresenterState.Minimized)
                    presenter.Restore();
                Activate();
                FocusSearch();
                suggested = null;
                if (suggestFormat.IsChecked != true || previous == 0 || previous == Hwnd) return;
                await GuardAsync(async () =>
                {
                    var result = await CallAsync(new { op = "suggest", hwnd = previous.ToInt64(), requested = true });
                    if (shortcut == null || suggestFormat.IsChecked != true) return;
                    suggested = result.GetString();
                    if (SelectedClip != null) await ShowClipAsync();
                });
            }));
        }
        else
        {
            shortcut.Dispose();
            shortcut = null;
            suggested = null;
        }
        if (shortcutButton != null) shortcutButton.Content = shortcut == null ? "Enable Ctrl+Alt+V" : "Release Ctrl+Alt+V";
    }

    private async Task ChoosePathsAsync()
    {
        var picker = new FileOpenPicker();
        WinRT.Interop.InitializeWithWindow.Initialize(picker, Hwnd);
        picker.FileTypeFilter.Add("*");
        var files = await picker.PickMultipleFilesAsync();
        if (files.Count > 0) await ReviewPathsAsync(files.Select(f => f.Path).ToArray());
    }

    private async Task ReviewPathsAsync(string[] paths)
    {
        var review = await CallAsync(new { op = "reviewPaths", paths });
        if (hostDialog || hostClosing) return;
        var dialog = new ContentDialog
        {
            XamlRoot = Root.XamlRoot, RequestedTheme = Root.RequestedTheme,
            Title = paths.Length == 1 ? "Save this path?" : $"Save {paths.Length} paths in one history item?",
            Content = new StackPanel { Spacing = 12, Children = {
                Paragraph("Only the paths will be saved. The original files must remain available. Clipboard capture stays unchanged."),
                new ScrollViewer { MaxHeight = 320, Content = Paragraph(string.Join("\n", review.EnumerateArray().Select(p => p.ToString()))) } } },
            PrimaryButtonText = "Save paths", CloseButtonText = "Cancel", DefaultButton = ContentDialogButton.Close
        };
        hostDialog = true;
        try { if (await dialog.ShowAsync() != ContentDialogResult.Primary) return; }
        finally { hostDialog = false; }
        var id = (await ChangeLibraryAsync(new { op = "savePaths", paths, confirmed = true })).GetUInt64();
        updating = true;
        searchClips.Text = "";
        clipFilter.SelectedIndex = 0;
        updating = false;
        if (hostIndex != 0) GoTo(0);
        await ReloadAsync(id);
    }

    private async Task<JsonElement> ChangeLibraryAsync(object command)
    {
        activeChanges++;
        try { return await CallAsync(command); }
        finally { activeChanges--; }
    }

    private ListViewItem ClipRow(Clip clip, bool composing)
    {
        int number = picks.IndexOf(clip.Id);
        string order = number >= 0 ? $"Compose item {number + 1}, " : "";
        string kind = clip.Pinned ? $"Pinned {clip.Kind}" : clip.Kind;
        string time = clip.At.LocalDateTime.ToString("g");
        string description = $"{order}{clip.Title}, {kind}, {time}";
        var title = RustyUi.Cell(clip.Title);
        title.FontWeight = Microsoft.UI.Text.FontWeights.SemiBold;
        var labels = new StackPanel { Spacing = 3, Margin = new Thickness(0, 7, 0, 7) };
        labels.Children.Add(title);
        labels.Children.Add(RustyUi.Cells((RustyUi.Cell(composing ? kind : clip.Kind, muted: true), 1),
            (RustyUi.Cell(time, true, true), 1.65)));
        string glyph = clip.Kind switch { "Image" => "\uEB9F", "Files" => "\uE8B7", "Snippet" => "\uE943", _ => "\uE8D2" };
        FrameworkElement marker = number >= 0 ? RustyUi.Badge($"{number + 1}") : new FontIcon { Glyph = glyph, FontSize = 17 };
        marker.MinWidth = 30;
        var row = new ListViewItem
        {
            Tag = clip, Style = StyleFor("ResultItem"),
            Content = Row(marker, labels, new FontIcon { Glyph = clip.Pinned && !composing ? "\uE718" : "", FontSize = 13, Width = 14 })
        };
        AutomationProperties.SetName(row, description);
        ToolTipService.SetToolTip(row, description);
        if (!composing)
        {
            var menu = new MenuFlyout();
            void Command(string label, Func<Task> action)
            {
                var item = new MenuFlyoutItem { Text = label };
                item.Click += async (_, _) => await GuardAsync(action);
                menu.Items.Add(item);
            }
            Command("Copy", () => CopyAsync(clip));
            Command(clip.Pinned ? "Unpin" : "Pin", () => PinAsync(clip));
            Command(clip.Kind == "Snippet" ? "Edit" : "Rename", () => EditAsync(clip));
            if (clip.IsText) Command(number >= 0 ? "Remove from Compose" : "Add to Compose", () => TogglePickAsync(clip));
            Command("Remove", () => RemoveAsync(clip));
            row.ContextFlyout = menu;
        }
        return row;
    }

    private async Task TogglePickAsync(Clip clip)
    {
        if (!picks.Remove(clip.Id)) picks.Add(clip.Id);
        await ReloadAsync(clip.Id);
    }

    private async Task ReloadAsync(ulong? prefer = null)
    {
        int ticket = ++revision;
        var response = await CallAsync(new { op = "list", query = searchClips.Text, filter = clipFilter.SelectedItem });
        if (ticket != revision) return;
        ulong? previous = prefer ?? SelectedClip?.Id;
        updating = true;
        try
        {
            watching = response.GetProperty("watching").GetBoolean();
            days = response.GetProperty("days").GetInt32();
            sessionState.Text = watching ? "Capture on" : "Capture off";
            if (captureToggle != null) captureToggle.Content = watching ? "Pause capture" : "Enable capture";
            privacyState.Text = watching ? "Listening for new copies until you pause or close Recall." : "Off · snippets still work.";
            if (formats.Length == 0)
            {
                formats = response.GetProperty("destinations").EnumerateArray().Select(v => v.ToString()).ToArray();
                destination.ItemsSource = new[] { "Original" }.Concat(formats).ToArray();
                separator.ItemsSource = response.GetProperty("separators").EnumerateArray().Select(v => v.ToString()).ToArray();
                separator.SelectedIndex = destination.SelectedIndex = 0;
            }
            history.Items.Clear();
            clips.Clear();
            var visible = new List<Clip>();
            foreach (var row in response.GetProperty("items").EnumerateArray())
            {
                var clip = new Clip(row.GetProperty("id").GetUInt64(), row.GetProperty("revision").GetUInt64(),
                    row.GetProperty("title").ToString(), row.GetProperty("kind").ToString(), row.GetProperty("pinned").GetBoolean(),
                    DateTimeOffset.FromUnixTimeSeconds(row.GetProperty("at").GetInt64()));
                clips.Add(clip.Id, clip);
                if (row.GetProperty("visible").GetBoolean()) visible.Add(clip);
            }
            if (picks.RemoveAll(id => !clips.ContainsKey(id)) != 0) Notify("Removed or expired items were dropped from Compose.");
            foreach (var clip in visible) history.Items.Add(ClipRow(clip, false));
            history.SelectedIndex = visible.Count == 0 ? -1 : Math.Max(0, visible.FindIndex(c => c.Id == previous));
            if (prefer.HasValue && history.SelectedItem != null) history.ScrollIntoView(history.SelectedItem);
            libraryCount.Text = $"{visible.Count} of {clips.Count} saved  ·  {picks.Count} in Compose";
            int skipped = response.GetProperty("unreadable").GetInt32();
            if (skipped > 0) Notify($"{skipped} unreadable entries were left untouched.", InfoBarSeverity.Warning);
            refreshTimer.Stop();
            refreshTimer.Interval = watching ? TimeSpan.FromMilliseconds(550) : TimeSpan.FromMinutes(1);
            if (watching || clips.Values.Any(c => !c.Pinned && c.Kind != "Snippet")) refreshTimer.Start();
        }
        finally { updating = false; }
        await ShowClipAsync();
        await ShowPicksAsync();
    }

    private async Task ShowClipAsync()
    {
        int ticket = ++detailTicket;
        detail.Children.Clear();
        if (SelectedClip is not { } clip)
        {
            if (history.Items.Count > 0)
            {
                library.Show();
                detail.Children.Add(RustyUi.Empty("\uE77F", "Select a clip", "Choose a saved item to preview or copy it."));
            }
            else if (clips.Count == 0)
                library.Show(RustyUi.Empty("\uE943", "Keep a snippet ready",
                    "Choose New snippet to save a reply or command. To save new copies automatically, enable capture in Privacy."));
            else
                library.Show(new StackPanel
                {
                    Spacing = 10, Children = {
                        RustyUi.Empty("\uE721", "No matching clips", "Try a different title, phrase or path, or search all item types."),
                        ActionButton("Clear search and filter", async () =>
                        {
                            searchTimer.Stop();
                            updating = true;
                            searchClips.Text = "";
                            clipFilter.SelectedIndex = 0;
                            updating = false;
                            FocusSearch();
                            await ReloadAsync();
                        })
                    }
                });
            return;
        }
        library.Show();
        detail.Children.Add(Caption("Loading preview…"));
        var value = await CallAsync(new { op = "detail", item = clip.Reference });
        if (ticket != detailTicket) return;
        detail.Children.Clear();
        var title = Heading(clip.Title);
        title.TextWrapping = TextWrapping.Wrap;
        title.IsTextSelectionEnabled = true;
        detail.Children.Add(title);
        Button ClipAction(string glyph, string label, Func<Task> action)
        {
            var button = IconButton(glyph, label);
            button.Click += async (_, _) => await GuardAsync(action);
            return button;
        }
        var management = RustyUi.Toolbar(
            ClipAction(clip.Pinned ? "\uE77A" : "\uE718", clip.Pinned ? "Unpin" : "Pin", () => PinAsync(clip)),
            ClipAction("\uE70F", clip.Kind == "Snippet" ? "Edit snippet" : "Rename", () => EditAsync(clip)),
            ClipAction("\uE74D", "Delete saved copy", () => RemoveAsync(clip)));
        detail.Children.Add(Row(RustyUi.Badge(clip.Pinned ? $"Pinned {clip.Kind}" : clip.Kind),
            Hint(value.GetProperty("info").ToString()), management));
        var copy = ActionButton("Copy", () => CopyAsync(clip), true);
        ToolTipService.SetToolTip(copy, "Copy the original (Enter)");
        var actions = new List<UIElement> { copy };
        if (clip.IsText)
        {
            var smart = ActionButton(suggested == null ? "Smart Paste…" : $"Smart Paste…  ·  {suggested}",
                () => SmartPasteAsync([clip.Reference], "None", suggested));
            var pick = ActionButton(picks.Contains(clip.Id) ? "Remove from Compose" : "Add to Compose", () => TogglePickAsync(clip));
            ToolTipService.SetToolTip(smart, "Choose a destination and review the conversion (Ctrl+Enter)");
            ToolTipService.SetToolTip(pick, "Toggle this item (Ctrl+Space). Open Compose with Ctrl+J.");
            actions.Add(smart);
            actions.Add(pick);
        }
        detail.Children.Add(RustyUi.Toolbar(actions.ToArray()));
        if (value.TryGetProperty("png", out var png))
        {
            using var stream = new InMemoryRandomAccessStream();
            using var writer = new DataWriter(stream);
            writer.WriteBytes(Convert.FromBase64String(png.ToString()));
            await writer.StoreAsync();
            writer.DetachStream();
            stream.Seek(0);
            var bitmap = new BitmapImage();
            await bitmap.SetSourceAsync(stream);
            if (ticket != detailTicket) return;
            var picture = new Image { Source = bitmap, MaxHeight = 420 };
            AutomationProperties.SetName(picture, clip.Title);
            detail.Children.Add(RustyUi.Inset(picture));
        }
        else detail.Children.Add(RustyUi.Inset(Paragraph(value.GetProperty("text").ToString())));
    }

    private async Task EditAsync(Clip? clip)
    {
        bool snippet = clip is null || clip.Kind == "Snippet";
        var title = new TextBox { Header = "Name", Text = clip?.Title ?? "", MaxLength = 512 };
        var body = new TextBox
        {
            Header = "Snippet", AcceptsReturn = true, TextWrapping = TextWrapping.Wrap, MinHeight = 160, MaxHeight = 290,
            IsSpellCheckEnabled = false, IsTextPredictionEnabled = false, Visibility = ShowIf(snippet)
        };
        if (clip is not null && snippet)
            body.Text = (await CallAsync(new { op = "snippet", item = clip.Reference })).ToString();
        var error = new TextBlock { TextWrapping = TextWrapping.Wrap };
        var dialog = new ContentDialog
        {
            XamlRoot = Root.XamlRoot, RequestedTheme = Root.RequestedTheme,
            Title = clip is null ? "New snippet" : snippet ? "Edit snippet" : "Rename",
            PrimaryButtonText = "Save", CloseButtonText = "Cancel",
            Content = new StackPanel { Spacing = 12, Children = { title, body, error } }
        };
        ulong? saved = null;
        dialog.PrimaryButtonClick += async (_, args) =>
        {
            var deferral = args.GetDeferral();
            try
            {
                saved = (await CallAsync(new { op = "save", item = clip?.Reference, title = title.Text, body = body.Text })).GetUInt64();
            }
            catch (PreviewException ex) { error.Text = ex.Message; args.Cancel = true; }
            finally { deferral.Complete(); }
        };
        if (hostDialog || hostClosing) return;
        hostDialog = true;
        try { await dialog.ShowAsync(); }
        finally { hostDialog = false; }
        if (saved is null) return;
        updating = true;
        searchClips.Text = "";
        clipFilter.SelectedIndex = 0;
        updating = false;
        await ReloadAsync(saved);
    }

    private async Task PinAsync(Clip clip)
    {
        if (clip.Pinned && clip.Kind != "Snippet" && clip.At.AddDays(days) < DateTimeOffset.UtcNow &&
            !await ConfirmAsync("Unpin expired item?", "This entry is older than your retention period and will be removed.", "Unpin")) return;
        await ChangeLibraryAsync(new { op = "pin", item = clip.Reference });
        await ReloadAsync(clip.Id);
    }

    private async Task RemoveAsync(Clip clip)
    {
        if (!await ConfirmAsync("Remove this item?", "This deletes the saved copy only. Your system clipboard and original files are not changed.", "Remove")) return;
        await ChangeLibraryAsync(new { op = "remove", item = clip.Reference });
        await ReloadAsync();
    }

    private async Task CopyAsync(Clip clip)
    {
        await ChangeLibraryAsync(new { op = "copy", item = clip.Reference, hwnd = Hwnd.ToInt64() });
        Notify("Copied. Paste with Ctrl+V.", InfoBarSeverity.Success);
    }

    private static StackPanel RenderPaste(JsonElement preview)
    {
        var body = new StackPanel { Spacing = 8 };
        body.Children.Add(Hint(preview.GetProperty("info").ToString()));
        var plain = Paragraph(preview.GetProperty("text").ToString());
        if (preview.TryGetProperty("formatted", out var rich) && rich.ValueKind == JsonValueKind.Object)
        {
            var formatted = new TextBlock { TextWrapping = TextWrapping.Wrap, IsTextSelectionEnabled = true };
            bool first = true;
            foreach (var line in rich.GetProperty("lines").EnumerateArray())
            {
                if (!first) formatted.Inlines.Add(new Run { Text = line.GetProperty("cell").GetBoolean() ? "   │   " : "\n" });
                first = false;
                if (line.GetProperty("bullet").GetBoolean()) formatted.Inlines.Add(new Run { Text = "•  " });
                int heading = line.GetProperty("heading").GetInt32();
                foreach (var span in line.GetProperty("spans").EnumerateArray())
                {
                    var run = new Run { Text = span.GetProperty("text").ToString() };
                    if (heading > 0 || span.GetProperty("bold").GetBoolean()) run.FontWeight = Microsoft.UI.Text.FontWeights.Bold;
                    if (heading > 0) run.FontSize = 22 - heading;
                    if (span.GetProperty("italic").GetBoolean()) run.FontStyle = Windows.UI.Text.FontStyle.Italic;
                    if (span.GetProperty("code").GetBoolean()) run.FontFamily = new FontFamily("Consolas");
                    formatted.Inlines.Add(run);
                }
            }
            if (rich.GetProperty("shortened").GetBoolean()) formatted.Inlines.Add(new Run { Text = "\n… (preview shortened)" });
            body.Children.Add(formatted);
            body.Children.Add(new Expander { Header = "Plain text fallback", Content = plain, HorizontalAlignment = HorizontalAlignment.Stretch });
        }
        else body.Children.Add(plain);
        return body;
    }

    private async Task SmartPasteAsync(object[] items, string between, string? initial)
    {
        if (hostDialog || hostClosing || formats.Length == 0) return;
        var format = new ComboBox
        {
            Header = "Destination", HorizontalAlignment = HorizontalAlignment.Stretch,
            ItemsSource = formats, SelectedIndex = Math.Max(0, Array.IndexOf(formats, initial))
        };
        var preview = new ScrollViewer { MaxHeight = Math.Max(180, Root.ActualHeight - 340) };
        var dialog = new ContentDialog
        {
            XamlRoot = Root.XamlRoot, RequestedTheme = Root.RequestedTheme,
            Title = "Smart Paste", CloseButtonText = "Cancel", PrimaryButtonText = "Copy",
            Content = new StackPanel { Spacing = 12, Children = { format, preview } }, DefaultButton = ContentDialogButton.Close
        };
        int generation = 0;
        async Task RefreshAsync()
        {
            int ticket = ++generation;
            dialog.IsPrimaryButtonEnabled = false;
            preview.Content = Caption("Preparing preview…");
            try
            {
                var value = await CallAsync(new { op = "prepare", items, separator = between, destination = format.SelectedItem });
                if (ticket != generation) return;
                preview.Content = RustyUi.Inset(RenderPaste(value));
                dialog.PrimaryButtonText = $"Copy for {format.SelectedItem}";
                dialog.IsPrimaryButtonEnabled = true;
            }
            catch (PreviewException ex) { if (ticket == generation) preview.Content = Paragraph(ex.Message); }
        }
        format.SelectionChanged += async (_, _) => await GuardAsync(RefreshAsync);
        hostDialog = true;
        try
        {
            await RefreshAsync();
            if (await dialog.ShowAsync() == ContentDialogResult.Primary && format.SelectedItem is string selected)
                await CopyTextAsync(items, between, selected);
        }
        finally { hostDialog = false; }
    }

    private async Task CopyTextAsync(object[] items, string between, string format)
    {
        await ChangeLibraryAsync(new { op = "copyText", items, separator = between, destination = format, confirmed = true, hwnd = Hwnd.ToInt64() });
        Notify("Copied. Paste with Ctrl+V.", InfoBarSeverity.Success);
    }

    private Task MovePickAsync(int offset)
    {
        int index = ordered.SelectedIndex;
        int target = index + offset;
        if (index < 0 || target < 0 || target >= picks.Count) return Task.CompletedTask;
        if (offset == 0) picks.RemoveAt(index);
        else (picks[index], picks[target]) = (picks[target], picks[index]);
        return ShowPicksAsync(target);
    }

    private Task ShowPicksAsync(int? select = null)
    {
        int index = select ?? ordered.SelectedIndex;
        ordered.Items.Clear();
        foreach (ulong id in picks) ordered.Items.Add(ClipRow(clips[id], true));
        if (picks.Count > 0)
        {
            ordered.SelectedIndex = Math.Clamp(index, 0, picks.Count - 1);
            if (select.HasValue) ordered.ScrollIntoView(ordered.SelectedItem);
        }
        pickCount.Text = $"{picks.Count} selected  ·  session only";
        return PreviewPicksAsync();
    }

    private async Task PreviewPicksAsync()
    {
        int ticket = ++composeTicket;
        combined.Children.Clear();
        if (picks.Count == 0)
        {
            composer.Show(RustyUi.Empty("\uE8C8", "Build a combined copy",
                "Select text or a snippet in the library and press Ctrl+Space. Return with Ctrl+J to reorder and preview your picks before copying."));
            return;
        }
        composer.Show();
        var items = picks.Select(id => clips[id].Reference).ToArray();
        if (separator.SelectedItem is not string between || destination.SelectedItem is not string format) return;
        combined.Children.Add(Caption("Preparing preview…"));
        var preview = await CallAsync(new { op = "prepare", items, separator = between, destination = format });
        if (ticket != composeTicket) return;
        combined.Children.Clear();
        var copy = ActionButton("Copy as-is", () => CopyTextAsync(items, between, "Original"), format == "Original");
        var convert = ActionButton("Smart Paste…", () => SmartPasteAsync(items, between, format == "Original" ? suggested : format), format != "Original");
        ToolTipService.SetToolTip(copy, "Copy combined text without conversion (Ctrl+Shift+Enter)");
        ToolTipService.SetToolTip(convert, "Review and copy for a destination (Ctrl+Enter)");
        combined.Children.Add(RustyUi.Toolbar(copy, convert));
        if (format != "Original") combined.Children.Add(Hint($"Use Smart Paste to confirm the {format} conversion. Copy as-is keeps the original text."));
        combined.Children.Add(RustyUi.Inset(RenderPaste(preview)));
    }

    private async Task ChangeCaptureAsync()
    {
        if (!watching && !await ConfirmAsync("Enable capture for this session?",
            "New clipboard text, images and file paths may contain sensitive information. They will be stored locally until removed or expired. You can pause at any time.", "Enable capture")) return;
        watching = (await ChangeLibraryAsync(new { op = "watch", enabled = !watching, confirmed = true, hwnd = Hwnd.ToInt64() })).GetBoolean();
        await ReloadAsync();
    }

    private async Task ApplyDaysAsync()
    {
        if (retention.SelectedIndex < 0) return;
        int next = new[] { 1, 7, 30 }[retention.SelectedIndex];
        if (next < days && !await ConfirmAsync("Shorten history?", "Older unpinned items will be deleted immediately. Snippets stay.", "Apply")) return;
        await ChangeLibraryAsync(new { op = "days", days = next });
        await ReloadAsync();
        Notify("Retention updated.", InfoBarSeverity.Success);
    }

    private async Task ClearHistoryAsync()
    {
        if (!await ConfirmAsync("Clear unpinned history?", "Pins, snippets, original files and the Windows clipboard stay unchanged.", "Clear history")) return;
        await ChangeLibraryAsync(new { op = "clear" });
        await ReloadAsync();
    }

    partial void OnPreviewClosed()
    {
        refreshTimer.Stop();
        searchTimer.Stop();
        shortcut?.Dispose();
    }
}
