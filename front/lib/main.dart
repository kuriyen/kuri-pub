// kuri-pub's front end: from a browser, browse the home's depot by kind, open
// a version, pick versions or a list, and deliver them to the depot's share,
// where a PC's mod manager reads them.

import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart' show FontLoader, rootBundle;
import 'package:kuri_link/kuri_link.dart' show KuriLinkLib;

import 'depot.dart';
import 'download.dart';
import 'download_view.dart';
import 'front.dart';
import 'home_library.dart';
import 'library.dart';
import 'library_client.dart';
import 'library_view.dart';
import 'nexus.dart';
import 'patch.dart';
import 'platform/export.dart';
import 'sample_library.dart';
import 'shelf.dart';
import 'wabisabi/theme/typography.dart';
import 'wabisabi/theme/wab_theme.dart';

Future<void> main() async {
  final ticket = takeTicket();
  final front = Front()
    ..reload = reloadPage
    ..serving = readServing
    ..markReopen = markReopen
    ..takeReopen = takeReopen;
  front.downloads.save = saveFile;
  runApp(KuriPub(front: front, libraryFor: (_) => homeLibrary(front)));
  unawaited(loadFullKai());
  final ready = () async {
    await KuriLinkLib.init(externalLibrary: await loadLibrary());
    await front.open(ticket, app: await readThisApp());
  }();
  exposeHooks(front, ready, ticket);
  await ready.catchError((_) {}); // shown on the screen by `front`
}

/// The home's library, as the person this page is paired for reads it; the
/// sample where it cannot be reached, with why.
Library homeLibrary(Front front) {
  final sample = (SampleLibrary(), sampleProgress());
  final reach = front.reachLibrary;
  if (reach == null) return Library(sample.$1, sample.$2);
  final client = LibraryClient.reaching(reach);
  return Library(HomeLibrary(client), PersonProgress(client), fallback: sample);
}

/// WenKai whole: 15 MB, so it is fetched only once the first frame is
/// drawn. Until it is in, text in the theme is drawn in WabKai's Latin cut,
/// and any other character in the fallback fonts the page serves (Noto);
/// once it is in, the engine lays text out again with it.
Future<void> loadFullKai() async {
  await WidgetsBinding.instance.endOfFrame;
  try {
    await (FontLoader(
      kWabKaiFullFamily,
    )..addFont(rootBundle.load('fonts/wabisabi/WabKai-Regular.ttf'))).load();
  } catch (e) {
    // The fallback fonts stand in; nothing else depends on it.
    debugPrint('WenKai not loaded: $e');
  }
}

class KuriPub extends StatefulWidget {
  const KuriPub({
    super.key,
    required this.front,
    this.shelfFor = _shelfFor,
    this.hooks = const PatchHooks(openLink: openLink, pickArchive: pickArchive),
    this.libraryFor,
  });

  final Front front;

  /// The patch tab's model, on the depot once it is open; a test gives its
  /// own.
  final Shelf Function(Depot depot) shelfFor;
  final PatchHooks hooks;

  /// The library tab's model, on the depot once it is open; with none, the
  /// page has no library tab.
  final Library Function(Depot depot)? libraryFor;

  static Shelf _shelfFor(Depot depot) =>
      Shelf(depot, fetch: fetchText, openKeys: NexusKey.open);

  @override
  State<KuriPub> createState() => _KuriPubState();
}

/// wabisabi's theme (lib/wabisabi/), light and dark, with its WenKai as the
/// face of all text, as the kit means it; its theme alone names WenKai only
/// as the fallback, which leaves Latin text in Material's Roboto.
final _wabLight = _allKai(WabTheme.materialTheme(lightTheme: true));
final _wabDark = _allKai(WabTheme.materialTheme(lightTheme: false));

ThemeData _allKai(ThemeData t) {
  // WabKai is only WenKai's Latin cut here, so every style names the chain
  // that goes on to the whole font (lib/wabisabi/README.md).
  TextStyle? kai(TextStyle? s) => s?.copyWith(
    fontFamily: kWabKaiFamily,
    fontFamilyFallback: kWabKaiFallback,
  );
  TextTheme all(TextTheme tt) =>
      tt.apply(fontFamily: kWabKaiFamily, fontFamilyFallback: kWabKaiFallback);
  return t.copyWith(
    textTheme: all(t.textTheme),
    primaryTextTheme: all(t.primaryTextTheme),
    appBarTheme: t.appBarTheme.copyWith(
      titleTextStyle:
          kai(t.appBarTheme.titleTextStyle) ?? kai(t.textTheme.titleLarge),
      toolbarTextStyle:
          kai(t.appBarTheme.toolbarTextStyle) ?? kai(t.textTheme.bodyMedium),
    ),
  );
}

class _KuriPubState extends State<KuriPub> {
  /// Null follows the system's theme until the switch is pressed.
  bool? _dark = readDarkMode();

  Front get front => widget.front;

  Shelf? _shelf;
  Library? _library;

  /// The place shown, by its label; null until one is chosen here.
  String? _place = readPlace();

  /// The places visited, which are kept as they were left; the others are
  /// not built until they are visited.
  final _visited = <String>{};

  /// The places' own: so that a place keeps its state when the shell
  /// changes shape around it, from a rail beside it to a bar under it.
  final _body = GlobalKey();

  List<_Place> get _places => [
    if (widget.libraryFor != null)
      _Place(
        'Library',
        Icons.auto_stories_outlined,
        Icons.auto_stories,
        () => LibraryTab(library: _library ??= widget.libraryFor!(front.depot)),
      ),
    _Place(
      'Patch',
      Icons.extension_outlined,
      Icons.extension,
      () => PatchTab(
        shelf: _shelf ??= widget.shelfFor(front.depot),
        hooks: widget.hooks,
        downloads: front.downloads,
      ),
    ),
    _Place(
      'Depot',
      Icons.inventory_2_outlined,
      Icons.inventory_2,
      () => Browse(front: front),
    ),
  ];

  void _go(String place) {
    setState(() => _place = place);
    writePlace(place);
  }

  /// The places, one shown: a rail beside them on a wide screen, a bar
  /// under them on a phone. A page opens where this browser last was, or
  /// at the library, or at the depot where there is no library.
  Widget _shell() => LayoutBuilder(
    builder: (context, box) {
      final places = _places;
      final labels = [for (final p in places) p.label];
      final shown = labels.contains(_place)
          ? _place!
          : (widget.libraryFor != null ? 'Library' : 'Depot');
      final at = labels.indexOf(shown);
      _visited.add(shown);
      final body = Stack(
        key: _body,
        children: [
          for (final p in places)
            Offstage(
              key: ValueKey(p.label),
              offstage: p.label != shown,
              child: TickerMode(
                enabled: p.label == shown,
                child: _visited.contains(p.label)
                    ? p.build()
                    : const SizedBox.shrink(),
              ),
            ),
        ],
      );
      if (box.maxWidth < narrowWidth) {
        return Column(
          children: [
            Expanded(child: body),
            NavigationBar(
              selectedIndex: at,
              onDestinationSelected: (i) => _go(labels[i]),
              destinations: [
                for (final p in places)
                  NavigationDestination(
                    icon: Icon(p.icon),
                    selectedIcon: Icon(p.selectedIcon),
                    label: p.label,
                  ),
              ],
            ),
          ],
        );
      }
      return Row(
        children: [
          NavigationRail(
            selectedIndex: at,
            labelType: NavigationRailLabelType.all,
            onDestinationSelected: (i) => _go(labels[i]),
            destinations: [
              for (final p in places)
                NavigationRailDestination(
                  icon: Icon(p.icon),
                  selectedIcon: Icon(p.selectedIcon),
                  label: Text(p.label),
                ),
            ],
          ),
          const VerticalDivider(width: 1),
          Expanded(child: body),
        ],
      );
    },
  );

  void _toggleDark(bool darkNow) {
    setState(() => _dark = !darkNow);
    writeDarkMode(!darkNow);
  }

  @override
  Widget build(BuildContext context) => MaterialApp(
    title: 'kuri-pub',
    theme: _wabLight,
    darkTheme: _wabDark,
    themeMode: switch (_dark) {
      true => ThemeMode.dark,
      false => ThemeMode.light,
      null => ThemeMode.system,
    },
    home: ListenableBuilder(
      listenable: front,
      builder: (context, _) {
        if (front.phase == Phase.ready && front.reopenSettings) {
          // The page reloaded into a change made from Settings: back there.
          front.reopenSettings = false;
          WidgetsBinding.instance.addPostFrameCallback(
            (_) => Navigator.of(context).push(
              MaterialPageRoute<void>(builder: (_) => Settings(front: front)),
            ),
          );
        }
        return Scaffold(
          appBar: AppBar(
            title: const Text('kuri-pub'),
            actions: [
              if (front.app != null && front.phase == Phase.ready)
                IconButton(
                  tooltip: 'Settings',
                  icon: const Icon(Icons.settings),
                  onPressed: () => Navigator.of(context).push(
                    MaterialPageRoute<void>(
                      builder: (_) => Settings(front: front),
                    ),
                  ),
                ),
              Padding(
                padding: const EdgeInsets.only(right: 16),
                child: Text(
                  front.status,
                  style: TextStyle(
                    color: front.statusIsError
                        ? Theme.of(context).colorScheme.error
                        : null,
                  ),
                ),
              ),
              Builder(
                builder: (context) {
                  final darkNow =
                      Theme.of(context).brightness == Brightness.dark;
                  return IconButton(
                    tooltip: darkNow ? 'Light mode' : 'Dark mode',
                    icon: Icon(darkNow ? Icons.light_mode : Icons.dark_mode),
                    onPressed: () => _toggleDark(darkNow),
                  );
                },
              ),
              const SizedBox(width: 8),
            ],
          ),
          body: switch (front.phase) {
            Phase.ready => _shell(),
            Phase.unpaired ||
            Phase.damagedTicket ||
            Phase.staleTicket => Unpaired(notice: front.notice),
            Phase.pairing => Pairing(notice: front.notice),
            _ => const SizedBox.shrink(),
          },
        );
      },
    ),
  );
}

/// A place of the page: the library, the patch tab, the depot.
class _Place {
  const _Place(this.label, this.icon, this.selectedIcon, this.build);
  final String label;
  final IconData icon;
  final IconData selectedIcon;
  final Widget Function() build;
}

/// While a link pairs: after a while without an answer, what that may
/// mean.
class Pairing extends StatelessWidget {
  const Pairing({super.key, this.notice});

  final String? notice;

  @override
  Widget build(BuildContext context) =>
      Padding(padding: const EdgeInsets.all(24), child: Text(notice ?? ''));
}

class Unpaired extends StatelessWidget {
  const Unpaired({super.key, this.notice});

  /// Why the link this page was opened with did not pair, if it did not.
  final String? notice;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.all(24),
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        if (notice case final notice?) ...[
          Text(
            notice,
            style: TextStyle(color: Theme.of(context).colorScheme.error),
          ),
          const SizedBox(height: 16),
        ],
        const Text('Pair this browser', style: TextStyle(fontSize: 20)),
        const SizedBox(height: 8),
        const Text(
          'Open this page with a browser ticket after the #, from '
          '`kuri-link-gateway pair browser`. The page reads it and removes it '
          'from the address bar and the history.',
        ),
      ],
    ),
  );
}

class Browse extends StatelessWidget {
  const Browse({super.key, required this.front});

  final Front front;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.all(16),
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Wrap(
          spacing: 8,
          runSpacing: 8,
          children: [
            if (front.kinds.isEmpty) const Text('The depot is empty.'),
            for (final k in front.kinds)
              ChoiceChip(
                label: Text('${k.kind}  ${k.names}'),
                selected: front.kind == k.kind,
                onSelected: (_) => front.showNames(k.kind),
              ),
          ],
        ),
        const SizedBox(height: 16),
        Expanded(
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Expanded(child: Names(front: front)),
              const VerticalDivider(),
              Expanded(child: Versions(front: front)),
            ],
          ),
        ),
        const Divider(),
        Basket(front: front),
      ],
    ),
  );
}

class Names extends StatelessWidget {
  const Names({super.key, required this.front});

  final Front front;

  @override
  Widget build(BuildContext context) => ListView(
    children: [
      if (front.kind != null)
        ListTile(
          title: Text(front.kind!, style: const TextStyle(fontSize: 18)),
        ),
      for (final n in front.names)
        ListTile(
          selected: front.name == n.name,
          title: Text(n.name),
          subtitle: Text(
            [
              '${n.versions} version${n.versions == 1 ? '' : 's'}',
              for (final MapEntry(:key, :value) in n.channels.entries)
                '$key: $value',
            ].join(' · '),
          ),
          onTap: () => front.showVersions(n.name),
        ),
      if (front.namesNext != null)
        TextButton(
          onPressed: () => front.showNames(front.kind!, more: true),
          child: const Text('More'),
        ),
    ],
  );
}

class Versions extends StatelessWidget {
  const Versions({super.key, required this.front});

  final Front front;

  @override
  Widget build(BuildContext context) {
    final detail = front.detail;
    return ListView(
      children: [
        if (front.name != null)
          ListTile(
            title: Text(front.name!, style: const TextStyle(fontSize: 18)),
          ),
        for (final v in front.versions)
          ListTile(
            selected:
                detail?.version == v.version && detail?.name == front.name,
            leading: Checkbox(
              value: front.selected.containsKey(v.manifest),
              onChanged: (on) => front.select(
                Pick(front.kind!, front.name!, v.version, v.manifest),
                on ?? false,
              ),
            ),
            title: Text(v.version),
            subtitle: Text(when(v.published)),
            onTap: () => front.showDetail(front.kind!, front.name!, v.version),
          ),
        if (front.versionsNext != null)
          TextButton(
            onPressed: () => front.showVersions(front.name!, more: true),
            child: const Text('More'),
          ),
        if (detail != null)
          Detail(
            manifest: detail,
            downloads: front.downloads,
            depot: front.depot,
          ),
      ],
    );
  }
}

class Detail extends StatelessWidget {
  const Detail({
    super.key,
    required this.manifest,
    required this.downloads,
    required this.depot,
  });

  final Manifest manifest;
  final Downloads downloads;
  final Depot depot;

  @override
  Widget build(BuildContext context) {
    final m = manifest;
    final muted = TextStyle(color: Theme.of(context).colorScheme.outline);
    return Padding(
      padding: const EdgeInsets.all(16),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            m.isList
                ? 'A list of ${m.deps.length}; delivering it delivers each.'
                : '${m.files.length} file${m.files.length == 1 ? '' : 's'}',
          ),
          const SizedBox(height: 8),
          if (offersDownload(m))
            AppFiles(manifest: m, downloads: downloads, depot: depot)
          else
            Table(
              columnWidths: const {1: IntrinsicColumnWidth()},
              children: [
                if (m.isList)
                  for (final d in m.deps)
                    TableRow(
                      children: [
                        Text('${d.kind} ${d.name}'),
                        Text(d.req, style: muted),
                      ],
                    )
                else
                  for (final f in m.files)
                    TableRow(
                      children: [
                        Text(f.path),
                        Text(size(f.size), style: muted),
                      ],
                    ),
              ],
            ),
        ],
      ),
    );
  }
}

/// This app's settings: asking for a change, and undoing the last one.
class Settings extends StatelessWidget {
  const Settings({super.key, required this.front});

  final Front front;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: front,
    builder: (context, _) {
      final last = front.lastChange;
      return Scaffold(
        appBar: AppBar(title: const Text('Settings')),
        body: ListView(
          children: [
            Converse(front: front),
            if (last != null)
              Padding(
                padding: const EdgeInsets.all(16),
                child: Row(
                  children: [
                    const Expanded(child: Text('Undo the last change')),
                    OutlinedButton(
                      onPressed: front.undo,
                      child: const Text('Undo'),
                    ),
                  ],
                ),
              ),
            if (front.undoError != null)
              Padding(
                padding: const EdgeInsets.symmetric(horizontal: 16),
                child: Text(
                  front.undoError!,
                  style: TextStyle(color: Theme.of(context).colorScheme.error),
                ),
              ),
          ],
        ),
      );
    },
  );
}

/// Asking for a change to this app: what was said, and a field to say
/// more. Once a change is made the page reloads into it.
class Converse extends StatefulWidget {
  const Converse({super.key, required this.front});

  final Front front;

  @override
  State<Converse> createState() => _ConverseState();
}

class _ConverseState extends State<Converse> {
  final _words = TextEditingController();

  @override
  void dispose() {
    _words.dispose();
    super.dispose();
  }

  Future<void> _send() async {
    final words = _words.text;
    // Cleared once sent, unless more was typed meanwhile; kept if not sent.
    final sent = await widget.front.converse(words);
    if (sent && mounted && _words.text == words) {
      _words.clear();
    }
  }

  @override
  Widget build(BuildContext context) {
    final front = widget.front;
    final c = front.conversation;
    final scheme = Theme.of(context).colorScheme;
    TextStyle? styleOf(String who) => switch (who) {
      'you' => const TextStyle(fontWeight: FontWeight.bold),
      'live' => TextStyle(color: scheme.primary, fontWeight: FontWeight.bold),
      'step' || 'candidate' => TextStyle(color: scheme.outline),
      'failed' || 'error' => TextStyle(color: scheme.error),
      _ => null,
    };
    return Padding(
      padding: const EdgeInsets.all(16),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          const Text('Ask for a change', style: TextStyle(fontSize: 16)),
          if (c != null)
            for (final line in c.lines)
              Padding(
                padding: const EdgeInsets.symmetric(vertical: 2),
                child: Text(line.text, style: styleOf(line.who)),
              ),
          Row(
            children: [
              Expanded(
                child: TextField(
                  controller: _words,
                  decoration: const InputDecoration(
                    hintText: 'What should change?',
                  ),
                  onSubmitted: (_) => _send(),
                ),
              ),
              const SizedBox(width: 8),
              FilledButton(onPressed: _send, child: const Text('Send')),
              if (c != null && c.open && !c.finished) ...[
                const SizedBox(width: 8),
                TextButton(
                  onPressed: front.endConversation,
                  child: const Text('Done'),
                ),
              ],
            ],
          ),
        ],
      ),
    );
  }
}

/// The widest the choice of layout grows to.
const _layoutWidth = 380.0;

class Basket extends StatelessWidget {
  const Basket({super.key, required this.front});

  final Front front;

  @override
  Widget build(BuildContext context) => Column(
    crossAxisAlignment: CrossAxisAlignment.start,
    children: [
      Wrap(
        spacing: 8,
        runSpacing: 8,
        children: [
          if (front.selected.isEmpty) const Text('Nothing selected.'),
          for (final p in front.selected.values)
            InputChip(
              label: Text('${p.kind} · ${p.name} · ${p.version}'),
              onDeleted: () => front.select(p, false),
            ),
        ],
      ),
      const SizedBox(height: 8),
      // Wraps on a narrow screen rather than overflowing it.
      Wrap(
        spacing: 16,
        runSpacing: 8,
        crossAxisAlignment: WrapCrossAlignment.center,
        children: [
          // At most this wide, a choice cut short where it does not fit,
          // rather than as wide as the longest and over a narrow screen's
          // edge.
          ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: _layoutWidth),
            child: DropdownButton<Layout>(
              isExpanded: true,
              value: front.layout,
              onChanged: (l) => front.setLayout(l!),
              items: const [
                DropdownMenuItem(
                  value: Layout.tree,
                  child: Text(
                    'kind / name / version / files',
                    overflow: TextOverflow.ellipsis,
                  ),
                ),
                DropdownMenuItem(
                  value: Layout.flat,
                  child: Text(
                    'kind / files (for MO2, a game\'s mod folder)',
                    overflow: TextOverflow.ellipsis,
                  ),
                ),
              ],
            ),
          ),
          FilledButton(
            onPressed: front.selected.isEmpty || front.delivering
                ? null
                : () => front.deliver().catchError((_) => const <Delivered>[]),
            child: const Text('Deliver to the share'),
          ),
        ],
      ),
      if (front.result.isNotEmpty)
        Padding(
          padding: const EdgeInsets.only(top: 8),
          child: SelectableText(
            front.result,
            style: TextStyle(
              fontFamily: 'monospace',
              color: front.resultIsError
                  ? Theme.of(context).colorScheme.error
                  : null,
            ),
          ),
        ),
    ],
  );
}

/// A time as a person reads it here, to the minute.
String when(DateTime t) {
  final l = t.toLocal();
  String two(int n) => n.toString().padLeft(2, '0');
  return '${l.year}-${two(l.month)}-${two(l.day)} ${two(l.hour)}:${two(l.minute)}';
}
