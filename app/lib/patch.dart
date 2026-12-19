// The patch tab: what the depot holds for each game, as a store's shelf of
// capsules, lists in their load order, where each came from, and updating
// each from its source. The model is `shelf.dart`; this draws it, in
// wabisabi's palette (lib/wabisabi/).

import 'package:flutter/material.dart';
import 'package:flutter/services.dart' show Clipboard, ClipboardData;

import 'depot.dart';
import 'download.dart';
import 'download_view.dart';
import 'front.dart' show size;
import 'main.dart' show when;
import 'nexus.dart';
import 'shelf.dart';
import 'wabisabi/theme/wab_colors.dart';

/// What the tab needs of the platform: opening a link in a new tab, and
/// asking for an archive on the person's machine.
class PatchHooks {
  const PatchHooks({required this.openLink, required this.pickArchive});
  final void Function(Uri url) openLink;
  final Future<PickedArchive?> Function() pickArchive;
}

/// Where a person makes a Nexus API key of their own.
final nexusKeyPage = Uri.https('next.nexusmods.com', '/settings/api-keys');

/// Below this width the tab lays itself out for a phone.
const narrowWidth = 600.0;

/// The width a capsule aims for; the shelf fits as many as it can.
const _capsuleWidth = 232.0;
const _gap = 14.0;

/// A capsule's picture is 16:9, as Nexus's pictures are, and its title and
/// version sit under it, on the card, not over the picture.
const _pictureRatio = 16 / 9;
const _captionHeight = 62.0;

class PatchTab extends StatefulWidget {
  const PatchTab({
    super.key,
    required this.shelf,
    required this.hooks,
    this.downloads,
  });

  final Shelf shelf;
  final PatchHooks hooks;

  /// Where an app's files are downloaded to this device; with none, an
  /// app offers no download.
  final Downloads? downloads;

  @override
  State<PatchTab> createState() => _PatchTabState();
}

class _PatchTabState extends State<PatchTab> {
  /// Held here, so the query outlives the toolbar's change of shape at
  /// [narrowWidth].
  final _search = TextEditingController();
  String get _filter => _search.text;

  Shelf get shelf => widget.shelf;

  @override
  void initState() {
    super.initState();
    _search.addListener(() => setState(() {}));
    if (shelf.items.isEmpty && !shelf.loading) shelf.load();
  }

  @override
  void dispose() {
    _search.dispose();
    super.dispose();
  }

  void _open(Item i) => showDialog<void>(
    context: context,
    builder: (_) => ItemDialog(
      shelf: shelf,
      item: i,
      hooks: widget.hooks,
      downloads: widget.downloads,
    ),
  );

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: shelf,
    builder: (context, _) => LayoutBuilder(
      builder: (context, box) {
        final narrow = box.maxWidth < narrowWidth;
        final pad = narrow ? 12.0 : 24.0;
        final game = shelf.game;
        final f = _filter.toLowerCase();
        final sections = {
          if (game != null)
            for (final MapEntry(key: s, value: all)
                in shelf.sections(game).entries)
              s: [
                for (final i in all)
                  if (f.isEmpty || i.name.toLowerCase().contains(f)) i,
              ],
        }..removeWhere((_, v) => v.isEmpty);
        final width = box.maxWidth - 2 * pad;
        final columns = ((width + _gap) / (_capsuleWidth + _gap)).floor().clamp(
          2,
          8,
        );
        final tile = (width - _gap * (columns - 1)) / columns;
        final grid = SliverGridDelegateWithFixedCrossAxisCount(
          crossAxisCount: columns,
          mainAxisSpacing: _gap,
          crossAxisSpacing: _gap,
          mainAxisExtent: tile / _pictureRatio + _captionHeight,
        );
        return CustomScrollView(
          slivers: [
            SliverPadding(
              padding: EdgeInsets.fromLTRB(pad, 16, pad, 0),
              sliver: SliverToBoxAdapter(
                child: Toolbar(
                  shelf: shelf,
                  hooks: widget.hooks,
                  narrow: narrow,
                  search: _search,
                ),
              ),
            ),
            if (shelf.message.isNotEmpty)
              SliverPadding(
                padding: EdgeInsets.fromLTRB(pad, 12, pad, 0),
                sliver: SliverToBoxAdapter(
                  child: Notice(
                    text: shelf.message,
                    error: shelf.messageIsError,
                    onClose: () => shelf.say(''),
                  ),
                ),
              ),
            if (shelf.loadError != null)
              SliverPadding(
                padding: EdgeInsets.fromLTRB(pad, 12, pad, 0),
                sliver: SliverToBoxAdapter(
                  child: Notice(text: shelf.loadError!, error: true),
                ),
              ),
            if (shelf.loading && shelf.items.isEmpty)
              SliverPadding(
                padding: EdgeInsets.fromLTRB(pad, 28, pad, 24),
                sliver: SliverGrid(
                  gridDelegate: grid,
                  delegate: SliverChildBuilderDelegate(
                    (_, _) => const Capsule.placeholder(),
                    childCount: columns * 2,
                  ),
                ),
              )
            else if (shelf.items.isEmpty)
              const SliverFillRemaining(
                hasScrollBody: false,
                child: Empty(
                  icon: Icons.inventory_2_outlined,
                  title: 'Nothing for a game is on the depot yet',
                  body:
                      'Mods, patches and lists published to the depot show '
                      'up here, by game.',
                ),
              )
            else if (sections.isEmpty)
              SliverFillRemaining(
                hasScrollBody: false,
                child: Empty(
                  icon: Icons.search_off,
                  title: 'Nothing here is called "$_filter"',
                  body: 'Another word, or another game above.',
                ),
              ),
            for (final MapEntry(key: s, value: shown) in sections.entries) ...[
              SliverPadding(
                padding: EdgeInsets.fromLTRB(pad, 28, pad, 12),
                sliver: SliverToBoxAdapter(
                  child: SectionHeader(
                    title: s.title,
                    count: shown.length,
                    action:
                        s != Section.lists &&
                            shelf.nexus != null &&
                            shown.any((i) => i.ref != null)
                        ? TextButton.icon(
                            icon: const Icon(Icons.update, size: 18),
                            label: const Text('Check all on Nexus'),
                            onPressed: () => shelf.checkAll(game!),
                          )
                        : null,
                  ),
                ),
              ),
              if (s == Section.lists)
                SliverPadding(
                  padding: EdgeInsets.symmetric(horizontal: pad),
                  sliver: SliverList.separated(
                    itemCount: shown.length,
                    separatorBuilder: (_, _) => const SizedBox(height: _gap),
                    itemBuilder: (_, n) => ListBanner(
                      shelf: shelf,
                      list: shown[n],
                      narrow: narrow,
                      onTap: () => _open(shown[n]),
                    ),
                  ),
                )
              else
                SliverPadding(
                  padding: EdgeInsets.symmetric(horizontal: pad),
                  sliver: SliverGrid(
                    gridDelegate: grid,
                    delegate: SliverChildBuilderDelegate(
                      (_, n) =>
                          Capsule(item: shown[n], onTap: () => _open(shown[n])),
                      childCount: shown.length,
                    ),
                  ),
                ),
            ],
            const SliverPadding(padding: EdgeInsets.only(bottom: 32)),
          ],
        );
      },
    ),
  );
}

/// The games, the search, and the key: one row wide, two on a phone.
class Toolbar extends StatelessWidget {
  const Toolbar({
    super.key,
    required this.shelf,
    required this.hooks,
    required this.narrow,
    required this.search,
  });

  final Shelf shelf;
  final PatchHooks hooks;
  final bool narrow;
  final TextEditingController search;

  @override
  Widget build(BuildContext context) {
    final wab = WabColors.of(context);
    final keyed = shelf.nexus != null;
    final field = TextField(
      controller: search,
      decoration: InputDecoration(
        isDense: true,
        prefixIcon: const Icon(Icons.search, size: 20),
        hintText: 'Find a mod',
        filled: true,
        fillColor: wab.surfaceColor,
        border: OutlineInputBorder(
          borderRadius: BorderRadius.circular(20),
          borderSide: BorderSide(color: wab.lineColor),
        ),
        enabledBorder: OutlineInputBorder(
          borderRadius: BorderRadius.circular(20),
          borderSide: BorderSide(color: wab.lineColor),
        ),
      ),
    );
    final tools = [
      IconButton(
        tooltip: 'Read the depot again',
        icon: const Icon(Icons.refresh),
        onPressed: shelf.loading ? null : shelf.load,
      ),
      narrow
          ? IconButton(
              tooltip: keyed
                  ? 'Nexus key: ${shelf.user?.name ?? 'kept'}'
                  : 'Nexus key',
              icon: Icon(keyed ? Icons.key : Icons.key_off),
              color: keyed ? Theme.of(context).colorScheme.primary : null,
              onPressed: () => _key(context),
            )
          : OutlinedButton.icon(
              icon: Icon(keyed ? Icons.key : Icons.key_off, size: 18),
              label: Text(
                keyed
                    ? 'Nexus${shelf.user == null ? '' : ': ${shelf.user!.name}'}'
                    : 'Nexus key',
              ),
              onPressed: () => _key(context),
            ),
    ];
    final games = GameSwitcher(shelf: shelf);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (narrow) ...[
          games,
          const SizedBox(height: 10),
          Row(
            children: [
              Expanded(child: field),
              ...tools,
            ],
          ),
        ] else
          Row(
            children: [
              Expanded(child: games),
              const SizedBox(width: 16),
              SizedBox(width: 240, child: field),
              const SizedBox(width: 8),
              ...tools,
            ],
          ),
        SizedBox(
          height: 3,
          child: shelf.loading ? const LinearProgressIndicator() : null,
        ),
      ],
    );
  }

  void _key(BuildContext context) => showDialog<void>(
    context: context,
    builder: (_) => KeyDialog(shelf: shelf, hooks: hooks),
  );
}

/// The games on the shelf, one pill each, in a row that scrolls sideways
/// where it does not fit.
class GameSwitcher extends StatelessWidget {
  const GameSwitcher({super.key, required this.shelf});

  final Shelf shelf;

  @override
  Widget build(BuildContext context) {
    return SingleChildScrollView(
      scrollDirection: Axis.horizontal,
      child: Row(
        children: [
          for (final MapEntry(key: g, value: n) in shelf.games.entries)
            Padding(
              padding: const EdgeInsets.only(right: 8),
              child: _GamePill(
                title: gameTitle(g),
                count: n,
                on: g == shelf.game,
                onTap: () {
                  shelf.game = g;
                  shelf.say('');
                },
              ),
            ),
        ],
      ),
    );
  }
}

/// One game in the switcher: the one shown is outlined in the theme's
/// primary colour, on a tint of it, its text staying the text's colour.
class _GamePill extends StatelessWidget {
  const _GamePill({
    required this.title,
    required this.count,
    required this.on,
    required this.onTap,
  });

  final String title;
  final int count;
  final bool on;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final wab = WabColors.of(context);
    final primary = Theme.of(context).colorScheme.primary;
    final text = Theme.of(context).textTheme;
    return Material(
      color: on ? primary.withValues(alpha: 0.14) : wab.surfaceColor,
      shape: StadiumBorder(
        side: BorderSide(
          color: on ? primary : wab.lineColor,
          width: on ? 1.5 : 1,
        ),
      ),
      child: InkWell(
        customBorder: const StadiumBorder(),
        onTap: onTap,
        child: Padding(
          padding: const EdgeInsets.fromLTRB(16, 8, 10, 8),
          child: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              Text(
                title,
                style: text.titleSmall?.copyWith(color: wab.textColor),
              ),
              const SizedBox(width: 8),
              Container(
                padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 1),
                decoration: BoxDecoration(
                  color: on ? primary : wab.lineColor.withValues(alpha: 0.3),
                  borderRadius: BorderRadius.circular(10),
                ),
                child: Text(
                  '$count',
                  style: text.labelMedium?.copyWith(
                    color: on ? Colors.white : wab.textColor,
                  ),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

class SectionHeader extends StatelessWidget {
  const SectionHeader({
    super.key,
    required this.title,
    required this.count,
    this.action,
  });

  final String title;
  final int count;
  final Widget? action;

  @override
  Widget build(BuildContext context) {
    final wab = WabColors.of(context);
    final text = Theme.of(context).textTheme;
    return Row(
      crossAxisAlignment: CrossAxisAlignment.center,
      children: [
        Text(title, style: text.titleLarge),
        const SizedBox(width: 10),
        Text('$count', style: text.titleMedium?.copyWith(color: wab.hintColor)),
        const SizedBox(width: 16),
        Expanded(child: Divider(color: wab.lineColor)),
        if (action != null) ...[const SizedBox(width: 8), action!],
      ],
    );
  }
}

/// A line the shelf has to say, with a way to put it away.
class Notice extends StatelessWidget {
  const Notice({
    super.key,
    required this.text,
    required this.error,
    this.onClose,
  });

  final String text;
  final bool error;
  final VoidCallback? onClose;

  @override
  Widget build(BuildContext context) {
    final wab = WabColors.of(context);
    final color = error ? wab.sealColor : wab.mutedColor;
    return Container(
      padding: const EdgeInsets.fromLTRB(14, 8, 4, 8),
      decoration: BoxDecoration(
        color: color.withValues(alpha: 0.08),
        border: Border(left: BorderSide(color: color, width: 3)),
        borderRadius: BorderRadius.circular(4),
      ),
      child: Row(
        children: [
          Icon(
            error ? Icons.error_outline : Icons.info_outline,
            size: 18,
            color: color,
          ),
          const SizedBox(width: 10),
          Expanded(
            child: SelectableText(
              text,
              style: TextStyle(color: error ? wab.sealColor : wab.textColor),
            ),
          ),
          if (onClose != null)
            IconButton(
              iconSize: 18,
              visualDensity: VisualDensity.compact,
              tooltip: 'Dismiss',
              icon: const Icon(Icons.close),
              onPressed: onClose,
            ),
        ],
      ),
    );
  }
}

class Empty extends StatelessWidget {
  const Empty({
    super.key,
    required this.icon,
    required this.title,
    required this.body,
  });

  final IconData icon;
  final String title;
  final String body;

  @override
  Widget build(BuildContext context) {
    final wab = WabColors.of(context);
    final text = Theme.of(context).textTheme;
    return Center(
      child: Padding(
        padding: const EdgeInsets.all(32),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            Icon(icon, size: 56, color: wab.lineColor),
            const SizedBox(height: 16),
            Text(title, style: text.titleMedium, textAlign: TextAlign.center),
            const SizedBox(height: 6),
            Text(
              body,
              style: text.bodyMedium?.copyWith(color: wab.hintColor),
              textAlign: TextAlign.center,
            ),
          ],
        ),
      ),
    );
  }
}

/// A picture: Nexus's picture of the mod where the key has fetched it,
/// else the name's initials on a gradient of its own.
class Cover extends StatelessWidget {
  const Cover({super.key, required this.name, this.picture, this.big = false});

  final String name;
  final Uri? picture;

  /// Whether the initials are for a large picture.
  final bool big;

  static String initials(String name) => [
    for (final w in name.split(RegExp(r"[\s_\-()'.]+")))
      if (w.isNotEmpty) w.characters.first.toUpperCase(),
  ].take(2).join();

  @override
  Widget build(BuildContext context) {
    final hue = (name.hashCode % 360).toDouble();
    final initials = DecoratedBox(
      decoration: BoxDecoration(
        gradient: LinearGradient(
          begin: Alignment.topLeft,
          end: Alignment.bottomRight,
          colors: [
            HSLColor.fromAHSL(1, hue, 0.30, 0.30).toColor(),
            HSLColor.fromAHSL(1, (hue + 35) % 360, 0.32, 0.46).toColor(),
          ],
        ),
      ),
      child: Center(
        child: Text(
          Cover.initials(name),
          style: TextStyle(
            fontSize: big ? 56 : 30,
            letterSpacing: 2,
            color: Colors.white.withValues(alpha: 0.92),
          ),
        ),
      ),
    );
    final p = picture;
    if (p == null) return initials;
    return Image.network(
      p.toString(),
      fit: BoxFit.cover,
      width: double.infinity,
      height: double.infinity,
      // Nexus's image host may send no CORS headers: then the browser's
      // own image element draws it.
      webHtmlElementStrategy: WebHtmlElementStrategy.fallback,
      errorBuilder: (_, _, _) => initials,
      frameBuilder: (_, child, frame, sync) =>
          sync || frame != null ? child : initials,
    );
  }
}

/// What a check found, as a pill: an update in the seal's red, a possible
/// one outlined, up to date quietly.
class UpdatePill extends StatelessWidget {
  const UpdatePill({super.key, required this.check, this.onPicture = false});

  final UpdateCheck check;

  /// Over a picture: given a shadow, and nothing shown when up to date.
  final bool onPicture;

  @override
  Widget build(BuildContext context) {
    final wab = WabColors.of(context);
    final newest = check.newer.isEmpty ? null : check.newer.first.version;
    final (label, icon, fill, ink, line) = switch (check.state) {
      UpdateState.update => (
        newest == null || newest.isEmpty ? 'Update' : 'Update $newest',
        Icons.arrow_upward,
        wab.sealColor,
        Colors.white,
        wab.sealColor,
      ),
      UpdateState.maybe => (
        'Maybe newer',
        Icons.help_outline,
        onPicture ? const Color(0xD0201A14) : Colors.transparent,
        onPicture ? Colors.white : wab.textColor,
        onPicture ? const Color(0xD0201A14) : wab.textColor,
      ),
      UpdateState.current => (
        'Up to date',
        Icons.check,
        onPicture ? wab.paperWhite : Colors.transparent,
        wab.mutedColor,
        wab.lineColor,
      ),
    };
    if (onPicture && check.state == UpdateState.current) {
      return const SizedBox.shrink();
    }
    return Container(
      padding: const EdgeInsets.fromLTRB(6, 2, 8, 2),
      decoration: BoxDecoration(
        color: fill,
        border: Border.all(color: line),
        borderRadius: BorderRadius.circular(10),
        boxShadow: onPicture
            ? const [BoxShadow(color: Color(0x55000000), blurRadius: 4)]
            : null,
      ),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          Icon(icon, size: 13, color: ink),
          const SizedBox(width: 3),
          Text(
            label,
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            style: TextStyle(fontSize: 12, color: ink, height: 1.3),
          ),
        ],
      ),
    );
  }
}

/// A mod or a patch on the shelf: its picture, and under it its name and
/// version, as a store shows a game.
class Capsule extends StatelessWidget {
  const Capsule({super.key, required Item this.item, required this.onTap});

  /// A capsule still being read.
  const Capsule.placeholder({super.key}) : item = null, onTap = null;

  final Item? item;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) {
    final wab = WabColors.of(context);
    final text = Theme.of(context).textTheme;
    final item = this.item;
    final check = item?.check;
    return Card(
      margin: EdgeInsets.zero,
      clipBehavior: Clip.antiAlias,
      elevation: 0,
      color: wab.surfaceColor,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(8),
        side: BorderSide(color: wab.lineColor.withValues(alpha: 0.6)),
      ),
      child: InkWell(
        onTap: onTap,
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            AspectRatio(
              aspectRatio: _pictureRatio,
              child: item == null
                  ? ColoredBox(color: wab.lineColor.withValues(alpha: 0.35))
                  : Stack(
                      fit: StackFit.expand,
                      children: [
                        Cover(name: item.name, picture: item.mod?.picture),
                        if (check != null)
                          Positioned(
                            left: 8,
                            top: 8,
                            right: 8,
                            child: Align(
                              alignment: Alignment.topLeft,
                              child: UpdatePill(check: check, onPicture: true),
                            ),
                          ),
                        if (item.checking)
                          const Positioned(
                            right: 8,
                            top: 8,
                            child: SizedBox.square(
                              dimension: 16,
                              child: CircularProgressIndicator(
                                strokeWidth: 2,
                                color: Colors.white,
                              ),
                            ),
                          ),
                      ],
                    ),
            ),
            Expanded(
              child: Padding(
                padding: const EdgeInsets.fromLTRB(10, 7, 10, 6),
                child: item == null
                    ? Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          _bar(wab, 0.8),
                          const SizedBox(height: 8),
                          _bar(wab, 0.4),
                        ],
                      )
                    : Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Text(
                            item.name,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: text.titleSmall?.copyWith(
                              color: wab.textColor,
                            ),
                          ),
                          const SizedBox(height: 2),
                          Row(
                            children: [
                              Flexible(
                                child: Text(
                                  item.version,
                                  maxLines: 1,
                                  overflow: TextOverflow.ellipsis,
                                  style: text.bodySmall?.copyWith(
                                    color: wab.hintColor,
                                    fontFamily: 'WabMono',
                                  ),
                                ),
                              ),
                              if (check?.state == UpdateState.current) ...[
                                const SizedBox(width: 6),
                                Icon(
                                  Icons.check_circle_outline,
                                  size: 14,
                                  color: wab.mutedColor,
                                  semanticLabel: 'Up to date',
                                ),
                              ],
                            ],
                          ),
                        ],
                      ),
              ),
            ),
          ],
        ),
      ),
    );
  }

  static Widget _bar(WabColors wab, double width) => FractionallySizedBox(
    widthFactor: width,
    child: Container(
      height: 10,
      decoration: BoxDecoration(
        color: wab.lineColor.withValues(alpha: 0.5),
        borderRadius: BorderRadius.circular(4),
      ),
    ),
  );
}

/// A list on the shelf: as wide as the shelf, its members' pictures in a
/// strip in load order, and what to do with it.
class ListBanner extends StatelessWidget {
  const ListBanner({
    super.key,
    required this.shelf,
    required this.list,
    required this.narrow,
    required this.onTap,
  });

  final Shelf shelf;
  final Item list;
  final bool narrow;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final wab = WabColors.of(context);
    final text = Theme.of(context).textTheme;
    final members = shelf.members(list);
    final updates = [
      for (final (_, i) in members)
        if (i?.check?.state == UpdateState.update) i!,
    ];
    final strip = LayoutBuilder(
      builder: (context, box) {
        final fit = (box.maxWidth / 120).floor();
        final shown = fit < 3 ? 3 : fit;
        return Row(
          children: [
            for (final (n, (d, i)) in members.take(shown).indexed)
              Expanded(
                child: Padding(
                  padding: EdgeInsets.only(left: n == 0 ? 0 : 2),
                  child: AspectRatio(
                    aspectRatio: _pictureRatio,
                    child: Stack(
                      fit: StackFit.expand,
                      children: [
                        Cover(name: d.name, picture: i?.mod?.picture),
                        Positioned(left: 4, top: 4, child: _Order(n + 1)),
                      ],
                    ),
                  ),
                ),
              ),
          ],
        );
      },
    );
    final about = Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      mainAxisSize: MainAxisSize.min,
      children: [
        Text(list.name, style: text.headlineSmall),
        const SizedBox(height: 4),
        Text(
          [
            '${members.length} in load order',
            'version ${list.version}',
            for (final MapEntry(:key, :value) in list.channels.entries)
              '$key: $value',
          ].join(' · '),
          style: text.bodyMedium?.copyWith(color: wab.hintColor),
        ),
        if (updates.isNotEmpty) ...[
          const SizedBox(height: 8),
          Text(
            '${updates.length} member${updates.length == 1 ? ' has' : 's have'} '
            'an update on Nexus',
            style: text.bodyMedium?.copyWith(color: wab.sealColor),
          ),
        ],
        const SizedBox(height: 12),
        Wrap(
          spacing: 8,
          runSpacing: 8,
          children: [
            FilledButton.icon(
              icon: const Icon(Icons.format_list_numbered, size: 18),
              label: const Text('Load order'),
              onPressed: onTap,
            ),
            if (shelf.managerKindFor(list) != null)
              OutlinedButton.icon(
                icon: const Icon(Icons.download, size: 18),
                label: const Text('BG3 Mod Manager'),
                onPressed: shelf.delivering
                    ? null
                    : () => shelf
                          .deliverForManager(list)
                          .then((_) {}, onError: (_) {}),
              ),
          ],
        ),
      ],
    );
    return Card(
      margin: EdgeInsets.zero,
      clipBehavior: Clip.antiAlias,
      elevation: 0,
      color: wab.surfaceColor,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(10),
        side: BorderSide(color: wab.lineColor.withValues(alpha: 0.6)),
      ),
      child: InkWell(
        onTap: onTap,
        child: narrow
            ? Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  strip,
                  Padding(padding: const EdgeInsets.all(14), child: about),
                ],
              )
            : Padding(
                padding: const EdgeInsets.all(14),
                child: Row(
                  crossAxisAlignment: CrossAxisAlignment.center,
                  children: [
                    Expanded(flex: 3, child: about),
                    const SizedBox(width: 20),
                    Expanded(
                      flex: 5,
                      child: ClipRRect(
                        borderRadius: BorderRadius.circular(6),
                        child: strip,
                      ),
                    ),
                  ],
                ),
              ),
      ),
    );
  }
}

/// A member's place in its list's load order.
class _Order extends StatelessWidget {
  const _Order(this.n);
  final int n;

  @override
  Widget build(BuildContext context) => Container(
    width: 22,
    height: 22,
    alignment: Alignment.center,
    decoration: const BoxDecoration(
      color: Color(0xB0000000),
      shape: BoxShape.circle,
    ),
    child: Text(
      '$n',
      style: const TextStyle(color: Colors.white, fontSize: 11, height: 1),
    ),
  );
}

/// The person's Nexus API key: typed here, kept in this browser, sent to
/// Nexus only.
class KeyDialog extends StatefulWidget {
  const KeyDialog({super.key, required this.shelf, required this.hooks});

  final Shelf shelf;
  final PatchHooks hooks;

  @override
  State<KeyDialog> createState() => _KeyDialogState();
}

class _KeyDialogState extends State<KeyDialog> {
  final _key = TextEditingController();
  String? _error;
  bool _busy = false;

  @override
  void dispose() {
    _key.dispose();
    super.dispose();
  }

  Future<void> _save(String? key) async {
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      await widget.shelf.setKey(key);
      if (mounted) Navigator.of(context).pop();
    } catch (e) {
      if (mounted) setState(() => _error = '$e');
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final kept = widget.shelf.nexus != null;
    return AlertDialog(
      title: const Text('Your Nexus Mods API key'),
      content: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 480),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            const Text(
              'With your own key, this page shows each mod\'s picture and '
              'checks Nexus for newer files. The key is kept in this browser '
              'only and is sent to api.nexusmods.com only: never to the '
              'depot or anyone else. A free account\'s key is enough; '
              'downloads stay a click on Nexus\'s page.',
            ),
            TextButton(
              onPressed: () => widget.hooks.openLink(nexusKeyPage),
              child: const Text('Get your key on Nexus (Personal API Key)'),
            ),
            TextField(
              controller: _key,
              obscureText: true,
              autocorrect: false,
              enableSuggestions: false,
              decoration: InputDecoration(
                labelText: kept
                    ? 'A new key, to replace the one kept'
                    : 'API key',
              ),
              onSubmitted: _busy ? null : _save,
            ),
            if (_error != null)
              Padding(
                padding: const EdgeInsets.only(top: 8),
                child: Text(
                  _error!,
                  style: TextStyle(color: WabColors.of(context).sealColor),
                ),
              ),
          ],
        ),
      ),
      actions: [
        if (kept)
          TextButton(
            onPressed: _busy ? null : () => _save(null),
            child: const Text('Forget the key'),
          ),
        TextButton(
          onPressed: () => Navigator.of(context).pop(),
          child: const Text('Cancel'),
        ),
        FilledButton(
          onPressed: _busy ? null : () => _save(_key.text),
          child: const Text('Keep'),
        ),
      ],
    );
  }
}

/// One item, opened: where it came from, its members if a list, updating
/// it from Nexus, and delivering it. A dialog wide; the whole screen on a
/// phone.
class ItemDialog extends StatefulWidget {
  const ItemDialog({
    super.key,
    required this.shelf,
    required this.item,
    required this.hooks,
    this.downloads,
  });

  final Shelf shelf;
  final Item item;
  final PatchHooks hooks;
  final Downloads? downloads;

  @override
  State<ItemDialog> createState() => _ItemDialogState();
}

class _ItemDialogState extends State<ItemDialog> {
  Layout _layout = Layout.tree;
  String? _error;
  PublishFromHome? _fromHome;
  Published? _published;
  bool _busy = false;

  Shelf get shelf => widget.shelf;
  Item get item => widget.item;

  Future<void> _run(Future<void> Function() go) async {
    setState(() {
      _busy = true;
      _error = null;
      _fromHome = null;
    });
    try {
      await go();
    } on PublishFromHome catch (e) {
      if (mounted) setState(() => _fromHome = e);
    } catch (e) {
      if (mounted) setState(() => _error = '$e');
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _publish({NexusFile? file}) => _run(() async {
    // A pairing that cannot publish goes to the command at once: no
    // archive is asked for, nor read, to be refused.
    if (shelf.mayPublish == false) {
      throw await shelf.fromHome(
        item,
        version: file?.version ?? '',
        file: file,
      );
    }
    final picked = await widget.hooks.pickArchive();
    if (picked == null || !mounted) return;
    final suggested = file?.version ?? item.mod?.version ?? '';
    // Refused before a version is asked for: it would not be read anyway.
    final tooLarge = shelf.tooLarge(item, picked, suggested, file: file);
    if (tooLarge != null) throw tooLarge;
    final version = await askVersion(
      context,
      archive: picked.name,
      suggested: suggested,
      fromNexus: file,
    );
    if (version == null) return;
    final p = await shelf.publishArchive(
      item,
      picked,
      version: version,
      file: file,
    );
    if (mounted) setState(() => _published = p);
  });

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: shelf,
    builder: (context, _) {
      final narrow = MediaQuery.sizeOf(context).width < narrowWidth;
      final body = _body(context, narrow);
      return narrow
          ? Dialog.fullscreen(child: body)
          : Dialog(
              clipBehavior: Clip.antiAlias,
              child: ConstrainedBox(
                constraints: const BoxConstraints(
                  maxWidth: 820,
                  maxHeight: 760,
                ),
                child: body,
              ),
            );
    },
  );

  Widget _body(BuildContext context, bool narrow) {
    final wab = WabColors.of(context);
    final text = Theme.of(context).textTheme;
    final muted = text.bodyMedium?.copyWith(color: wab.hintColor);
    final ref = item.ref, mod = item.mod, source = item.source;
    final isList = item.manifest.isList;
    final members = isList ? shelf.members(item) : const <(Dep, Item?)>[];
    final pad = narrow ? 16.0 : 24.0;

    final links = Wrap(
      spacing: 4,
      children: [
        if (source != null)
          TextButton.icon(
            icon: const Icon(Icons.open_in_new, size: 16),
            label: Text('Source: ${source.host}'),
            onPressed: () => widget.hooks.openLink(source),
          ),
        if (ref != null)
          TextButton.icon(
            icon: const Icon(Icons.folder_open, size: 16),
            label: const Text('Files on Nexus'),
            onPressed: () => widget.hooks.openLink(ref.files()),
          ),
      ],
    );
    final title = Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(item.name, style: text.headlineSmall),
        const SizedBox(height: 4),
        Wrap(
          spacing: 6,
          runSpacing: 6,
          crossAxisAlignment: WrapCrossAlignment.center,
          children: [
            _Tag(item.kind),
            _Tag(item.version, mono: true),
            for (final MapEntry(:key, :value) in item.channels.entries)
              _Tag('$key → $value'),
            if (mod != null && mod.author.isNotEmpty)
              Text('by ${mod.author}', style: muted),
            if (item.check != null) UpdatePill(check: item.check!),
          ],
        ),
        if (mod != null && mod.summary.isNotEmpty) ...[
          const SizedBox(height: 10),
          Text(mod.summary, style: text.bodyMedium),
        ],
        links,
      ],
    );

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Expanded(
          child: ListView(
            padding: EdgeInsets.zero,
            children: [
              Stack(
                children: [
                  _picture(isList, members, mod, narrow),
                  if (narrow)
                    Positioned(
                      left: 8,
                      top: 8,
                      child: IconButton.filled(
                        tooltip: 'Close',
                        style: IconButton.styleFrom(
                          backgroundColor: const Color(0xA0000000),
                          foregroundColor: Colors.white,
                        ),
                        icon: const Icon(Icons.arrow_back),
                        onPressed: () => Navigator.of(context).pop(),
                      ),
                    ),
                ],
              ),
              Padding(
                padding: EdgeInsets.fromLTRB(pad, 16, pad, 8),
                child: title,
              ),
              if (widget.downloads case final downloads?
                  when offersDownload(item.manifest))
                Padding(
                  padding: EdgeInsets.fromLTRB(pad, 8, pad, 0),
                  child: AppFiles(
                    manifest: item.manifest,
                    downloads: downloads,
                    depot: shelf.depot,
                  ),
                ),
              if (isList) ..._loadOrder(context, members, pad, narrow),
              if (isList && shelf.managerKindFor(item) == null)
                Padding(
                  padding: EdgeInsets.fromLTRB(pad, 8, pad, 0),
                  child: Text(
                    'No BG3 Mod Manager archive of ${item.name} '
                    '${item.version} is on the depot yet: kuri-pub-bg3mm '
                    'makes it at home.',
                    style: muted,
                  ),
                ),
              if (!isList && ref != null) _updates(context, ref, pad),
              if (!isList)
                Padding(
                  padding: EdgeInsets.symmetric(horizontal: pad - 8),
                  child: Align(
                    alignment: Alignment.centerLeft,
                    child: TextButton.icon(
                      icon: const Icon(Icons.upload_file, size: 18),
                      onPressed: _busy ? null : () => _publish(),
                      label: Text(
                        shelf.mayPublish == false
                            ? 'Publish another version from home…'
                            : 'Publish another .zip as a new version… '
                                  '(up to 512 MiB)',
                      ),
                    ),
                  ),
                ),
              if (_published != null) _afterPublish(context, pad),
              if (_fromHome != null)
                Padding(
                  padding: EdgeInsets.fromLTRB(pad, 12, pad, 0),
                  child: FromHome(plan: _fromHome!),
                ),
              if (_error != null)
                Padding(
                  padding: EdgeInsets.fromLTRB(pad, 12, pad, 0),
                  child: Notice(text: _error!, error: true),
                ),
              if (shelf.message.isNotEmpty && _error == null)
                Padding(
                  padding: EdgeInsets.fromLTRB(pad, 12, pad, 0),
                  child: Notice(
                    text: shelf.message,
                    error: shelf.messageIsError,
                  ),
                ),
              const SizedBox(height: 16),
            ],
          ),
        ),
        _actions(context, isList, pad, narrow),
      ],
    );
  }

  Widget _picture(
    bool isList,
    List<(Dep, Item?)> members,
    NexusMod? mod,
    bool narrow,
  ) => isList
      ? SizedBox(
          height: narrow ? 120 : 150,
          child: Row(
            children: [
              for (final (d, i) in members.take(narrow ? 3 : 5))
                Expanded(
                  child: Cover(name: d.name, picture: i?.mod?.picture),
                ),
            ],
          ),
        )
      : AspectRatio(
          aspectRatio: narrow ? _pictureRatio : 3.2,
          child: Cover(name: item.name, picture: mod?.picture, big: true),
        );

  List<Widget> _loadOrder(
    BuildContext context,
    List<(Dep, Item?)> members,
    double pad,
    bool narrow,
  ) {
    final wab = WabColors.of(context);
    final text = Theme.of(context).textTheme;
    return [
      Padding(
        padding: EdgeInsets.fromLTRB(pad, 12, pad, 8),
        child: Row(
          children: [
            Text('Load order', style: text.titleMedium),
            const SizedBox(width: 8),
            Text(
              'top loads first',
              style: text.bodySmall?.copyWith(color: wab.hintColor),
            ),
          ],
        ),
      ),
      for (final (n, (d, i)) in members.indexed)
        Container(
          decoration: BoxDecoration(
            border: Border(
              top: BorderSide(color: wab.lineColor.withValues(alpha: 0.5)),
            ),
          ),
          padding: EdgeInsets.symmetric(horizontal: pad, vertical: 8),
          child: Row(
            children: [
              SizedBox(
                width: 28,
                child: Text(
                  '${n + 1}',
                  textAlign: TextAlign.right,
                  style: text.titleSmall?.copyWith(
                    color: wab.hintColor,
                    fontFamily: 'WabMono',
                  ),
                ),
              ),
              const SizedBox(width: 12),
              ClipRRect(
                borderRadius: BorderRadius.circular(3),
                child: SizedBox(
                  width: 64,
                  height: 36,
                  child: Cover(name: d.name, picture: i?.mod?.picture),
                ),
              ),
              const SizedBox(width: 12),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      d.name,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: text.bodyLarge,
                    ),
                    Text(
                      [
                        d.req,
                        if (i == null)
                          'not on the depot'
                        else if (i.version != d.req)
                          'the depot\'s is ${i.version}',
                      ].join(' · '),
                      style: text.bodySmall?.copyWith(
                        color: i == null ? wab.sealColor : wab.hintColor,
                        fontFamily: 'WabMono',
                      ),
                    ),
                    if (narrow)
                      if (i?.check case final c?
                          when c.state != UpdateState.current)
                        Padding(
                          padding: const EdgeInsets.only(top: 4),
                          child: UpdatePill(check: c),
                        ),
                  ],
                ),
              ),
              if (!narrow)
                if (i?.check case final c? when c.state != UpdateState.current)
                  UpdatePill(check: c),
            ],
          ),
        ),
    ];
  }

  Widget _updates(BuildContext context, NexusRef ref, double pad) {
    final wab = WabColors.of(context);
    final text = Theme.of(context).textTheme;
    final check = item.check;
    return Container(
      margin: EdgeInsets.fromLTRB(pad, 8, pad, 4),
      padding: const EdgeInsets.all(14),
      decoration: BoxDecoration(
        color: wab.backgroundColor,
        border: Border.all(color: wab.lineColor.withValues(alpha: 0.7)),
        borderRadius: BorderRadius.circular(8),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              Text('Updates', style: text.titleMedium),
              const Spacer(),
              if (shelf.nexus != null)
                FilledButton.icon(
                  icon: item.checking
                      ? const SizedBox.square(
                          dimension: 16,
                          child: CircularProgressIndicator(strokeWidth: 2),
                        )
                      : const Icon(Icons.update, size: 18),
                  label: const Text('Check for update'),
                  onPressed: item.checking ? null : () => shelf.checkFor(item),
                ),
            ],
          ),
          const SizedBox(height: 8),
          if (shelf.nexus == null)
            Text(
              'Add your Nexus API key (Nexus key, above the shelf) to check '
              'for a newer file here. Without it, see the files on Nexus.',
              style: text.bodyMedium?.copyWith(color: wab.hintColor),
            ),
          if (item.checkError != null)
            Notice(text: item.checkError!, error: true),
          if (check != null) ...[
            Text(
              check.note,
              style: text.bodyMedium?.copyWith(
                color: check.state == UpdateState.maybe
                    ? wab.woodyColor
                    : wab.textColor,
              ),
            ),
            for (final f in check.newer.take(5))
              Padding(
                padding: const EdgeInsets.only(top: 10),
                child: Wrap(
                  spacing: 8,
                  runSpacing: 6,
                  crossAxisAlignment: WrapCrossAlignment.center,
                  children: [
                    ConstrainedBox(
                      constraints: const BoxConstraints(minWidth: 220),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Text('${f.name} ${f.version}', style: text.bodyLarge),
                          Text(
                            '${f.fileName} · ${size(f.sizeKb * 1024)} · '
                            '${when(f.uploaded)} · file ${f.id}',
                            style: text.bodySmall?.copyWith(
                              color: wab.hintColor,
                            ),
                          ),
                        ],
                      ),
                    ),
                    OutlinedButton(
                      onPressed: () =>
                          widget.hooks.openLink(ref.files(file: f.id)),
                      child: const Text('Download on Nexus'),
                    ),
                    FilledButton(
                      onPressed: _busy ? null : () => _publish(file: f),
                      child: Text(
                        shelf.mayPublish == false
                            ? 'Publish it from home…'
                            : 'Publish the download… (.zip)',
                      ),
                    ),
                  ],
                ),
              ),
          ],
        ],
      ),
    );
  }

  Widget _afterPublish(BuildContext context, double pad) {
    final p = _published!;
    return Padding(
      padding: EdgeInsets.fromLTRB(pad, 12, pad, 0),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Notice(
            text: '${item.name} ${p.version} replaces ${p.previous}.',
            error: false,
          ),
          for (final l in p.lists)
            Padding(
              padding: const EdgeInsets.only(top: 8),
              child: Wrap(
                spacing: 12,
                crossAxisAlignment: WrapCrossAlignment.center,
                children: [
                  Text('${l.name} ${l.version} names ${p.previous}'),
                  FilledButton(
                    onPressed: _busy
                        ? null
                        : () => _run(() async {
                            await shelf.bumpList(l, p);
                            if (mounted) {
                              setState(
                                () => _published = Published(
                                  p.item,
                                  p.version,
                                  p.previous,
                                  p.created,
                                  [
                                    for (final o in p.lists)
                                      if (o != l) o,
                                  ],
                                ),
                              );
                            }
                          }),
                    child: Text(
                      'Publish ${l.name} ${nextVersion(l.version)} with it',
                    ),
                  ),
                ],
              ),
            ),
        ],
      ),
    );
  }

  Widget _actions(BuildContext context, bool isList, double pad, bool narrow) {
    final wab = WabColors.of(context);
    // Where in the share: a menu, so the bar keeps to one line.
    final layout = PopupMenuButton<Layout>(
      tooltip: _layout == Layout.tree
          ? 'Into the share as kind / name / version / files'
          : 'Into the share as kind / files',
      icon: Icon(
        _layout == Layout.tree ? Icons.account_tree_outlined : Icons.folder,
      ),
      initialValue: _layout,
      onSelected: (l) => setState(() => _layout = l),
      itemBuilder: (_) => const [
        PopupMenuItem(
          value: Layout.tree,
          child: Text('kind / name / version / files'),
        ),
        PopupMenuItem(
          value: Layout.flat,
          child: Text('kind / files (for MO2, a game\'s mod folder)'),
        ),
      ],
    );
    final each = OutlinedButton.icon(
      icon: const Icon(Icons.move_to_inbox, size: 18),
      label: Text(isList ? 'Deliver each member' : 'Deliver to the share'),
      onPressed: shelf.delivering
          ? null
          : () => _run(() => shelf.deliver(item, _layout)),
    );
    final manager = FilledButton.icon(
      icon: const Icon(Icons.download, size: 18),
      label: const Text('Deliver for BG3 Mod Manager'),
      onPressed: shelf.delivering || shelf.managerKindFor(item) == null
          ? null
          : () => _run(() => shelf.deliverForManager(item)),
    );
    return Container(
      padding: EdgeInsets.fromLTRB(pad, 10, pad, 10),
      decoration: BoxDecoration(
        color: wab.surfaceColor,
        border: Border(top: BorderSide(color: wab.lineColor)),
      ),
      child: narrow
          ? Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              mainAxisSize: MainAxisSize.min,
              children: [
                if (isList) ...[manager, const SizedBox(height: 6)],
                Row(
                  children: [
                    layout,
                    const SizedBox(width: 4),
                    Expanded(child: each),
                  ],
                ),
              ],
            )
          : Row(
              children: [
                layout,
                const SizedBox(width: 10),
                // One line where the labels fit, more where they do not.
                Expanded(
                  child: Wrap(
                    alignment: WrapAlignment.end,
                    spacing: 10,
                    runSpacing: 8,
                    children: [
                      each,
                      if (isList) manager,
                      TextButton(
                        onPressed: () => Navigator.of(context).pop(),
                        child: const Text('Close'),
                      ),
                    ],
                  ),
                ),
              ],
            ),
    );
  }
}

/// A publish this page will not make, laid out to be made at home: why,
/// the files the command's folder holds, and the command, to copy.
class FromHome extends StatefulWidget {
  const FromHome({super.key, required this.plan});

  final PublishFromHome plan;

  @override
  State<FromHome> createState() => _FromHomeState();
}

class _FromHomeState extends State<FromHome> {
  bool _copied = false;

  @override
  void didUpdateWidget(FromHome old) {
    super.didUpdateWidget(old);
    if (old.plan != widget.plan) _copied = false;
  }

  @override
  Widget build(BuildContext context) {
    final wab = WabColors.of(context);
    final text = Theme.of(context).textTheme;
    final plan = widget.plan;
    final mono = text.bodySmall?.copyWith(fontFamily: 'WabMono');
    return Container(
      padding: const EdgeInsets.all(14),
      decoration: BoxDecoration(
        color: wab.mutedColor.withValues(alpha: 0.08),
        border: Border(left: BorderSide(color: wab.mutedColor, width: 3)),
        borderRadius: BorderRadius.circular(4),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text('${plan.why}.', style: text.bodyMedium),
          const SizedBox(height: 6),
          Text(plan.how, style: text.bodyMedium),
          if (plan.files.isNotEmpty) ...[
            const SizedBox(height: 8),
            Text(
              'DIR holds',
              style: text.bodySmall?.copyWith(color: wab.hintColor),
            ),
            for (final f in plan.files) SelectableText(f, style: mono),
          ],
          const SizedBox(height: 8),
          Container(
            width: double.infinity,
            padding: const EdgeInsets.all(10),
            decoration: BoxDecoration(
              color: wab.backgroundColor,
              border: Border.all(color: wab.lineColor.withValues(alpha: 0.7)),
              borderRadius: BorderRadius.circular(4),
            ),
            child: SelectableText(plan.command, style: mono),
          ),
          Align(
            alignment: Alignment.centerLeft,
            child: TextButton.icon(
              icon: Icon(_copied ? Icons.check : Icons.copy, size: 16),
              label: Text(_copied ? 'Copied' : 'Copy the command'),
              onPressed: () async {
                await Clipboard.setData(ClipboardData(text: plan.command));
                if (mounted) setState(() => _copied = true);
              },
            ),
          ),
          for (final n in plan.notes)
            Padding(
              padding: const EdgeInsets.only(top: 4),
              child: Text(
                n,
                style: text.bodySmall?.copyWith(color: wab.woodyColor),
              ),
            ),
        ],
      ),
    );
  }
}

/// A small fact about an item, boxed.
class _Tag extends StatelessWidget {
  const _Tag(this.text, {this.mono = false});
  final String text;
  final bool mono;

  @override
  Widget build(BuildContext context) {
    final wab = WabColors.of(context);
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2),
      decoration: BoxDecoration(
        border: Border.all(color: wab.lineColor),
        borderRadius: BorderRadius.circular(4),
      ),
      child: Text(
        text,
        style: TextStyle(
          fontSize: 12,
          color: wab.textColor,
          fontFamily: mono ? 'WabMono' : null,
        ),
      ),
    );
  }
}

/// Asks what version a downloaded archive is to be published as.
Future<String?> askVersion(
  BuildContext context, {
  required String archive,
  required String suggested,
  NexusFile? fromNexus,
}) => showDialog<String>(
  context: context,
  builder: (context) =>
      _AskVersion(archive: archive, suggested: suggested, fromNexus: fromNexus),
);

class _AskVersion extends StatefulWidget {
  const _AskVersion({
    required this.archive,
    required this.suggested,
    this.fromNexus,
  });

  final String archive;
  final String suggested;
  final NexusFile? fromNexus;

  @override
  State<_AskVersion> createState() => _AskVersionState();
}

class _AskVersionState extends State<_AskVersion> {
  // Owned here, so it lives as long as the dialog, its closing included.
  late final _text = TextEditingController(text: widget.suggested);

  @override
  void dispose() {
    _text.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final why = badSegment(_text.text);
    return AlertDialog(
      title: const Text('Publish as which version?'),
      content: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(widget.archive),
          if (widget.fromNexus != null)
            Text(
              'Recorded as Nexus file ${widget.fromNexus!.id}: make sure this is '
              'the file you downloaded.',
            )
          else
            const Text(
              'Not recorded as any Nexus file, so later checks compare '
              'version text only.',
            ),
          TextField(
            controller: _text,
            autofocus: true,
            onChanged: (_) => setState(() {}),
            decoration: InputDecoration(
              labelText: 'Version',
              errorText: why == null ? null : 'Not a version: $why',
            ),
          ),
        ],
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.of(context).pop(),
          child: const Text('Cancel'),
        ),
        FilledButton(
          onPressed: why == null
              ? () => Navigator.of(context).pop(_text.text)
              : null,
          child: const Text('Publish'),
        ),
      ],
    );
  }
}
