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
    private readonly ListView history = new();
    private readonly ListView ordered = new();
    private readonly StackPanel detail = new() { Spacing = 12 };
    private readonly StackPanel combined = new() { Spacing = 12 };
    private readonly ComboBox separator = new() { Header = "Between items", HorizontalAlignment = HorizontalAlignment.Stretch };
    private readonly ComboBox destination = new() { Header = "Paste format", HorizontalAlignment = HorizontalAlignment.Stretch };
    private readonly ComboBox retention = new() { Header = "Unpinned history", ItemsSource = new[] { "1 day", "7 days", "30 days" } };
    private readonly TextBlock libraryCount = Caption("Opening encrypted library…");
    private readonly TextBlock sessionState = Caption("Capture off");
    private readonly TextBlock privacyState = Caption("");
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
    private readonly CheckBox suggestFormat = new() { Content = "Suggest a format from the previous app when I press the shortcut" };

    private static StackPanel Tools(params UIElement[] children)
    {
        var panel = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        foreach (var child in children) panel.Children.Add(child);
        return panel;
    }

    private static TextBlock Paragraph(string text) => new()
    {
        Text = text, TextWrapping = TextWrapping.Wrap, IsTextSelectionEnabled = true
    };

    private static Grid SplitRecall(FrameworkElement list, FrameworkElement preview)
    {
        var grid = new Grid { ColumnSpacing = 14 };
        grid.ColumnDefinitions.Add(new() { Width = new GridLength(0.92, GridUnitType.Star) });
        grid.ColumnDefinitions.Add(new() { Width = new GridLength(1.08, GridUnitType.Star) });
        grid.Children.Add(list);
        var scroll = new ScrollViewer { Content = Card(preview) };
        Grid.SetColumn(scroll, 1);
        grid.Children.Add(scroll);
        return grid;
    }

    private static Grid ListPane(FrameworkElement controls, ListView list)
    {
        var grid = new Grid { RowSpacing = 10 };
        grid.RowDefinitions.Add(new() { Height = GridLength.Auto });
        grid.RowDefinitions.Add(new());
        grid.Children.Add(controls);
        Grid.SetRow(list, 1);
        grid.Children.Add(list);
        return grid;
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
        clipFilter.ItemsSource = new[] { "All", "Pinned", "Snippet", "Text", "Image", "Files" };
        clipFilter.SelectedIndex = 0;
        var searchRow = new Grid { ColumnSpacing = 8 };
        searchRow.ColumnDefinitions.Add(new());
        searchRow.ColumnDefinitions.Add(new() { Width = GridLength.Auto });
        Grid.SetColumn(clipFilter, 1);
        searchRow.Children.Add(searchClips);
        searchRow.Children.Add(clipFilter);
        var library = SplitRecall(ListPane(new StackPanel
        {
            Spacing = 10, Children = { searchRow, libraryCount,
                Tools(ActionButton("Add files…", ChoosePathsAsync), ActionButton("Folder…", async () =>
                {
                    if (await OpenFolderAsync() is string folder) await ReviewPathsAsync([folder]);
                })), Caption("Drop files or folders to save their paths without copying contents.") }
        }, history), detail);
        sessionState.VerticalAlignment = VerticalAlignment.Center;
        AddPage("Library", "\uE77F", library, () => ReloadAsync(), Tools(sessionState,
            ActionButton("Privacy", () => { GoTo(2); return Task.CompletedTask; }),
            ActionButton("New snippet", () => EditAsync(null), true)));

        var orderTools = new StackPanel
        {
            Spacing = 10, Children = {
                pickCount, Tools(ActionButton("Move up", () => MovePickAsync(-1)), ActionButton("Down", () => MovePickAsync(1)),
                    ActionButton("Remove", () => MovePickAsync(0)))
            }
        };
        AddPage("Compose", "\uE8C8", SplitRecall(ListPane(orderTools, ordered), new StackPanel
        {
            Spacing = 12, Children = { separator, destination, combined }
        }), () => ReloadAsync(), Tools(
            ActionButton("Add from library", () => { GoTo(0); return Task.CompletedTask; }),
            ActionButton("Clear selection", () => { picks.Clear(); return ShowPicksAsync(); })));

        captureToggle = ActionButton("Enable capture", ChangeCaptureAsync, true);
        var enableKey = ActionButton("Enable Ctrl+Alt+V", ToggleShortcutAsync);
        shortcutButton = enableKey;
        var privacy = new StackPanel
        {
            Spacing = 14, Children = {
                Card(new StackPanel { Spacing = 10, Children = {
                    Heading("Clipboard capture"), privacyState,
                    Paragraph("Capture starts off every session. When enabled, new text, images and file paths are saved while this window is open. Windows history exclusions are respected, but not every app marks sensitive copies. Pause before copying private information."),
                    captureToggle
                }}),
                Card(new StackPanel { Spacing = 10, Children = {
                    Heading("Return to Recall"),
                    Paragraph("Register Ctrl+Alt+V for this session only. Optional suggestions check just the previous app’s executable name when you press the shortcut, never titles or documents. This does not enable clipboard capture."),
                    suggestFormat, enableKey
                }}),
                Card(new StackPanel { Spacing = 10, Children = {
                    Heading("Local library"),
                    Paragraph("Items are protected by Windows DPAPI for your account, separate from classic Recall. Up to 200 items or 64 MiB. Oldest unpinned history expires first; pins and snippets stay."),
                    retention, Tools(ActionButton("Apply retention", ApplyDaysAsync), ActionButton("Clear unpinned history", ClearHistoryAsync))
                }})
            }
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
            XamlRoot = Root.XamlRoot, Title = $"Save {paths.Length} paths in one history item?",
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
        string title = (number >= 0 ? $"{number + 1}. " : "") + clip.Title;
        string metadata = $"{(clip.Pinned ? "Pinned  ·  " : "")}{clip.Kind}  ·  {clip.At.LocalDateTime:g}";
        var labels = new StackPanel { Spacing = 3, Margin = new Thickness(0, 8, 0, 8) };
        labels.Children.Add(Label(title));
        labels.Children.Add(Caption(metadata));
        string glyph = clip.Kind switch { "Image" => "\uEB9F", "Files" => "\uE8B7", "Snippet" => "\uE943", _ => "\uE8D2" };
        var row = new ListViewItem
        {
            Tag = clip, HorizontalContentAlignment = HorizontalAlignment.Stretch,
            Content = Row(new FontIcon { Glyph = glyph, FontSize = 18 }, labels,
                new FontIcon { Glyph = clip.Pinned && !composing ? "\uE718" : "", FontSize = 13 })
        };
        AutomationProperties.SetName(row, $"{title}, {metadata}");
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
            detail.Children.Add(Heading(clips.Count == 0 ? "Keep a snippet ready" : "No matches"));
            detail.Children.Add(Paragraph(clips.Count == 0
                ? "Save a reply or command with New snippet. Capture is optional and can be enabled in Privacy."
                : "Try another search or switch the filter to All."));
            return;
        }
        detail.Children.Add(Caption("Loading preview…"));
        var value = await CallAsync(new { op = "detail", item = clip.Reference });
        if (ticket != detailTicket) return;
        detail.Children.Clear();
        var title = Heading(clip.Title);
        title.TextWrapping = TextWrapping.Wrap;
        detail.Children.Add(title);
        detail.Children.Add(Caption(value.GetProperty("info").ToString()));
        detail.Children.Add(Tools(ActionButton("Copy", () => CopyAsync(clip), true),
            ActionButton(clip.Pinned ? "Unpin" : "Pin", () => PinAsync(clip)),
            ActionButton(clip.Kind == "Snippet" ? "Edit" : "Rename", () => EditAsync(clip)),
            ActionButton("Delete", () => RemoveAsync(clip))));
        if (clip.IsText)
        {
            detail.Children.Add(ActionButton(suggested == null ? "Smart Paste…" : $"Smart Paste…  ·  {suggested}",
                () => SmartPasteAsync([clip.Reference], "None", suggested)));
            detail.Children.Add(ActionButton(picks.Contains(clip.Id) ? "Remove from Compose" : "Add to Compose", () => TogglePickAsync(clip)));
        }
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
            detail.Children.Add(picture);
        }
        else detail.Children.Add(Paragraph(value.GetProperty("text").ToString()));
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
            XamlRoot = Root.XamlRoot, Title = clip is null ? "New snippet" : snippet ? "Edit snippet" : "Rename",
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
        body.Children.Add(Caption(preview.GetProperty("info").ToString()));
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
        var format = new ComboBox { Header = "Destination", ItemsSource = formats, SelectedIndex = Math.Max(0, Array.IndexOf(formats, initial)) };
        var preview = new ScrollViewer { MaxHeight = Math.Max(180, Root.ActualHeight - 340) };
        var dialog = new ContentDialog
        {
            XamlRoot = Root.XamlRoot, Title = "Smart Paste", CloseButtonText = "Cancel", PrimaryButtonText = "Copy",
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
                preview.Content = RenderPaste(value);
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
        if (picks.Count > 0) ordered.SelectedIndex = Math.Clamp(index, 0, picks.Count - 1);
        pickCount.Text = $"{picks.Count} selected  ·  session only";
        return PreviewPicksAsync();
    }

    private async Task PreviewPicksAsync()
    {
        int ticket = ++composeTicket;
        combined.Children.Clear();
        if (picks.Count == 0)
        {
            combined.Children.Add(Heading("Build a combined copy"));
            combined.Children.Add(Paragraph("Add text and snippets from the library, then reorder them here. Nothing is copied until you choose Copy."));
            return;
        }
        var items = picks.Select(id => clips[id].Reference).ToArray();
        if (separator.SelectedItem is not string between || destination.SelectedItem is not string format) return;
        combined.Children.Add(Caption("Preparing preview…"));
        var preview = await CallAsync(new { op = "prepare", items, separator = between, destination = format });
        if (ticket != composeTicket) return;
        combined.Children.Clear();
        combined.Children.Add(Tools(ActionButton("Copy as-is", () => CopyTextAsync(items, between, "Original"), true),
            ActionButton("Smart Paste…", () => SmartPasteAsync(items, between, format == "Original" ? suggested : format))));
        combined.Children.Add(RenderPaste(preview));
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
