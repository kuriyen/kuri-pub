// What the front end shows and does, apart from how it is drawn: the screen
// and the harness's hooks both drive this.

import 'package:flutter/foundation.dart';

import 'package:kuri_link/kuri_link.dart' show newKey;

import 'depot.dart';
import 'home.dart';

/// A version picked for delivery.
class Pick {
  const Pick(this.kind, this.name, this.version, this.manifest);
  final String kind;
  final String name;
  final String version;
  final Digest manifest;
}

enum Phase {
  starting,
  unpaired,
  damagedTicket,
  pairing,
  connecting,
  ready,
  failed,
}

class Front extends ChangeNotifier {
  Phase phase = Phase.starting;
  String status = 'Starting…';
  bool statusIsError = false;

  Connection? _connection;
  Depot? _depot;
  Depot get depot => _depot!;

  /// Starts on `depot` already open, as a test does with a fake one.
  @visibleForTesting
  Future<void> openOn(Depot depot) async {
    _depot = depot;
    phase = Phase.ready;
    _say('Connected');
    await showKinds();
  }

  List<KindCount> kinds = const [];
  String? kind;
  List<NameEntry> names = [];
  String? namesNext;
  String? name;
  List<VersionEntry> versions = [];
  String? versionsNext;
  Manifest? detail;

  /// Picked versions, by manifest digest, in the order picked.
  final Map<Digest, Pick> selected = {};
  Layout layout = Layout.tree;
  bool delivering = false;
  String result = '';
  bool resultIsError = false;

  void _say(String text, {bool error = false}) {
    status = text;
    statusIsError = error;
    notifyListeners();
  }

  /// Pairs if a ticket came with the page, then connects with what is kept.
  /// `ticket` null means none came; empty means one came damaged.
  Future<void> open(String? ticket) async {
    try {
      final keep = await Keep.open();
      var key = keep.key;
      var home = keep.home;
      if (ticket != null && ticket.isEmpty) {
        phase = Phase.damagedTicket;
        _say(
          'The ticket after the # is damaged: copy it again, whole',
          error: true,
        );
        return;
      }
      if (ticket != null) {
        phase = Phase.pairing;
        _say('Pairing through the home\'s relay…');
        key ??= newKey();
        home = await pair(key, ticket);
        await keep.save(key, home);
      }
      if (key == null || home == null) {
        phase = Phase.unpaired;
        _say('Not paired');
        return;
      }
      phase = Phase.connecting;
      _say('Connecting…');
      _connection = await Connection.open(key, home);
      _depot = _connection!.depot;
      phase = Phase.ready;
      _say('Connected');
      await showKinds();
    } catch (e) {
      phase = Phase.failed;
      _say('$e', error: true);
      rethrow;
    }
  }

  Future<List<KindCount>> showKinds() async {
    kinds = await depot.kinds();
    notifyListeners();
    return kinds;
  }

  Future<Page<NameEntry>> showNames(String kind, {bool more = false}) async {
    final page = await depot.list(kind, after: more ? namesNext : null);
    if (!more || this.kind != kind) {
      names = [];
      name = null;
      versions = [];
      versionsNext = null;
      detail = null;
    }
    this.kind = kind;
    names = [...names, ...page.items];
    namesNext = page.next;
    notifyListeners();
    return page;
  }

  Future<Page<VersionEntry>> showVersions(
    String name, {
    bool more = false,
  }) async {
    final page = await depot.versions(
      kind!,
      name,
      after: more ? versionsNext : null,
    );
    if (!more || this.name != name) {
      versions = [];
      detail = null;
    }
    this.name = name;
    versions = [...versions, ...page.items];
    versionsNext = page.next;
    notifyListeners();
    return page;
  }

  Future<Manifest> showDetail(String kind, String name, String version) async {
    detail = await depot.manifest(kind, name, version);
    notifyListeners();
    return detail!;
  }

  void select(Pick pick, bool on) {
    if (on) {
      selected[pick.manifest] = pick;
    } else {
      selected.remove(pick.manifest);
    }
    notifyListeners();
  }

  void clearSelected() {
    selected.clear();
    notifyListeners();
  }

  void setLayout(Layout layout) {
    this.layout = layout;
    notifyListeners();
  }

  Future<List<Delivered>> deliver() async {
    delivering = true;
    result = 'Delivering…';
    resultIsError = false;
    notifyListeners();
    try {
      final items = await depot.deliver([...selected.keys], layout);
      result = items
          .map(
            (i) =>
                '${i.kind} ${i.name} ${i.version} in ${i.dir}: '
                '${i.copied} of ${i.files} files written (${size(i.bytes)})',
          )
          .join('\n');
      return items;
    } catch (e) {
      result = '$e';
      resultIsError = true;
      rethrow;
    } finally {
      delivering = false;
      notifyListeners();
    }
  }
}

String size(int n) => n < 1024
    ? '$n B'
    : n < 1 << 20
    ? '${(n / 1024).toStringAsFixed(1)} KiB'
    : n < 1 << 30
    ? '${(n / (1 << 20)).toStringAsFixed(1)} MiB'
    : '${(n / (1 << 30)).toStringAsFixed(1)} GiB';
