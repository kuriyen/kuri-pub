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

  /// The last change made to this app from its settings, `from` the version
  /// it replaced `to` the one it made: what Undo takes back. It outlives the
  /// reload into the new version.
  ({String from, String to})? get lastChange {
    final text = _prefs.getString(_lastChange);
    if (text == null) return null;
    final m = jsonDecode(text) as Map<String, dynamic>;
    return (from: m['from'] as String, to: m['to'] as String);
  }

  Future<void> setLastChange(({String from, String to})? change) =>
      change == null
      ? _prefs.remove(_lastChange)
      : _prefs.setString(
          _lastChange,
          jsonEncode({'from': change.from, 'to': change.to}),
        );

  Future<void> save(Uint8List key, PeerAddr home) async {
    await _prefs.setString(_key, base64.encode(key));
    await _prefs.setString(
      _home,
      jsonEncode({'id': home.id, 'addrs': home.addrs, 'relays': home.relays}),
    );
  }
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
