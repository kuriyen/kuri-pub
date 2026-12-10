// Reaching the home's depot: pairing by a browser ticket, and what the front
// end keeps between visits.

import 'dart:convert';
import 'dart:typed_data';

import 'package:kuri_link/kuri_link.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'builder.dart';
import 'depot.dart';

/// What the front end keeps between visits: its key and the home's address.
/// In a web page that is the origin's local storage, which only this origin
/// reads; clearing the site's data means pairing again.
class Keep {
  Keep(this._prefs);

  static const _key = 'kuri-pub.key';
  static const _home = 'kuri-pub.home';

  final SharedPreferences _prefs;

  static Future<Keep> open() async =>
      Keep(await SharedPreferences.getInstance());

  Uint8List? get key {
    final text = _prefs.getString(_key);
    return text == null ? null : base64.decode(text);
  }

  PeerAddr? get home {
    final text = _prefs.getString(_home);
    if (text == null) return null;
    final m = jsonDecode(text) as Map<String, dynamic>;
    return PeerAddr(
      id: m['id'] as String,
      addrs: (m['addrs'] as List).cast<String>(),
      relays: (m['relays'] as List).cast<String>(),
    );
  }

  static const _lastChange = 'kuri-pub.last-change';

  /// The last change made from this page's settings, which Undo takes
  /// back. It outlives the reload into the new version.
  Change? get lastChange {
    final text = _prefs.getString(_lastChange);
    if (text == null) return null;
    try {
      return Change.fromJson(jsonDecode(text));
    } on Object {
      return null;
    }
  }

  Future<void> setLastChange(Change? change) => change == null
      ? _prefs.remove(_lastChange)
      : _prefs.setString(_lastChange, jsonEncode(change.toJson()));

  static const _history = 'kuri-pub.history';
  static const _reopen = 'kuri-pub.reopen-settings';

  /// The most lines of a conversation kept.
  static const historyLines = 200;

  /// What was said about the app `kind`/`name` on `channel`, oldest first:
  /// `(who, text)` as [ChatLine] holds them. Lines kept for another app or
  /// channel are not this one's.
  List<(String, String)> history(String kind, String name, String channel) {
    final text = _prefs.getString(_history);
    if (text == null) return [];
    try {
      final m = jsonDecode(text) as Map<String, dynamic>;
      if ((m['kind'], m['name'], m['channel']) != (kind, name, channel)) {
        return [];
      }
      return [
        for (final l in m['lines'] as List)
          ((l as List)[0] as String, l[1] as String),
      ];
    } on Object {
      return [];
    }
  }

  /// Keeps the last [historyLines] of `lines` as what was said about the
  /// app.
  Future<void> setHistory(
    String kind,
    String name,
    String channel,
    List<(String, String)> lines,
  ) {
    final kept = lines.length > historyLines
        ? lines.sublist(lines.length - historyLines)
        : lines;
    return _prefs.setString(
      _history,
      jsonEncode({
        'kind': kind,
        'name': name,
        'channel': channel,
        'lines': [
          for (final (who, text) in kept) [who, text],
        ],
      }),
    );
  }

  /// Asks the page to open Settings once it has loaded again.
  Future<void> reopenSettings() => _prefs.setBool(_reopen, true);

  /// Whether the page was asked to open Settings, and forgets it.
  Future<bool> takeReopenSettings() async {
    final asked = _prefs.getBool(_reopen) ?? false;
    if (asked) await _prefs.remove(_reopen);
    return asked;
  }

  Future<void> save(Uint8List key, PeerAddr home) async {
    await _prefs.setString(_key, base64.encode(key));
    await _prefs.setString(
      _home,
      jsonEncode({'id': home.id, 'addrs': home.addrs, 'relays': home.relays}),
    );
  }
}

/// A change the builder made: it moved `channel` of `kind`/`name` from
/// `from` to `to`, leaving the channel at position `seq`.
class Change {
  const Change(
    this.kind,
    this.name,
    this.channel,
    this.from,
    this.to,
    this.seq,
  );
  final String kind;
  final String name;
  final String channel;
  final String from;
  final String to;
  final int seq;

  static Change fromJson(Object? json) => switch (json) {
    {
      'kind': final String kind,
      'name': final String name,
      'channel': final String channel,
      'from': final String from,
      'to': final String to,
      'seq': final int seq,
    } =>
      Change(kind, name, channel, from, to, seq),
    _ => throw const FormatException('not a change'),
  };

  Map<String, Object> toJson() => {
    'kind': kind,
    'name': name,
    'channel': channel,
    'from': from,
    'to': to,
    'seq': seq,
  };

  @override
  bool operator ==(Object other) =>
      other is Change &&
      (
            other.kind,
            other.name,
            other.channel,
            other.from,
            other.to,
            other.seq,
          ) ==
          (kind, name, channel, from, to, seq);

  @override
  int get hashCode => Object.hash(kind, name, channel, from, to, seq);

  @override
  String toString() => '$kind/$name $channel: $from → $to at $seq';
}

/// Redeems a browser ticket for `key` and returns the home's address.
///
/// Pairing needs only the key, to sign with, so this node binds to no relay:
/// a relay that carries only paired keys refuses a node bound to it before
/// its key is paired. The ticket's short-lived node does the relay work.
Future<PeerAddr> pair(Uint8List key, String ticket) async {
  final node = await LinkNode.startWithKey(key: key, relays: const []);
  try {
    return await node.pair(ticket: ticket);
  } finally {
    await node.shutdown();
  }
}

/// The depot, open: the node bound to the home's relays, and the client.
class Connection {
  Connection(this.node, this.depot, this.home);

  final LinkNode node;
  final Depot depot;
  final PeerAddr home;

  /// A client of the builder, `pub-build`, behind the same gateway. A
  /// page paired for browsing only is refused at its first request.
  Future<LinkClient> builder() => node.connect(peer: home, app: buildApp);

  /// Binds this device's node to the relays of `home`, an address [pair]
  /// returned, and opens the depot on it.
  static Future<Connection> open(Uint8List key, PeerAddr home) async {
    if (home.relays.isEmpty) {
      throw StateError(
        'the home names no relay, and a page has no other way in',
      );
    }
    final node = await LinkNode.startWithKey(key: key, relays: home.relays);
    try {
      final client = await node.connect(peer: home, app: app);
      return Connection(node, Depot(client), home);
    } catch (_) {
      await node.shutdown();
      rethrow;
    }
  }
}
