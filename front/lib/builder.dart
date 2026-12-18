// The builder as the front end sees it (docs/builder.md, "The
// conversation"): a conversation on the channel this app is served from,
// opened as `chat` on the Kuri Link app the builder serves for this app
// alone, [builderFor]. The person's words go out as items `{say}`; the
// builder's events come back as items of their own, a CBOR sequence each
// way. Each change the builder makes moves the channel itself, and Undo,
// [undoThrough], asks it to move the channel back.

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:cbor/cbor.dart';
import 'package:kuri_link/kuri_link.dart';

import 'depot.dart';

/// Kuri Link's name for the builder's application (`kuri_pub::chat::APP`).
const buildApp = 'pub-build';

/// The Kuri Link app through which the builder serves `kind/name` alone,
/// `pub-build:KIND:NAME` (`kuri_pub::chat::app_for`). A page is paired for
/// its own app's name, so it reaches that app's builder and no other's.
String builderFor(String kind, String name) => '$buildApp:$kind:$name';

/// The most a `say` may hold, in UTF-8 bytes (`kuri_pub::chat::MAX_SAY`).
const maxSay = 16 * 1024;

/// The most one item may take (`kuri_pub::chat::MAX_ITEM`).
const maxItem = 64 * 1024;

/// One event of the builder's.
sealed class ChatEvent {
  const ChatEvent();
}

/// The agent's words to the person.
class Said extends ChatEvent {
  const Said(this.text);
  final String text;
  @override
  bool operator ==(Object other) => other is Said && other.text == text;
  @override
  int get hashCode => text.hashCode;
  @override
  String toString() => 'Said($text)';
}

/// What the builder is doing, for a progress line.
class Step extends ChatEvent {
  const Step(this.what);
  final String what;
  @override
  bool operator ==(Object other) => other is Step && other.what == what;
  @override
  int get hashCode => what.hashCode;
  @override
  String toString() => 'Step($what)';
}

/// A candidate was published, and `channel` moved to it.
class Candidate extends ChatEvent {
  const Candidate(
    this.version,
    this.manifest,
    this.patch,
    this.channel, {
    this.previous,
    this.seq,
  });
  final String version;
  final Digest manifest;
  final Digest patch;
  final String channel;

  /// The version the channel pointed to before the builder moved it, when
  /// the builder says.
  final String? previous;

  /// The channel's position after the move, when the builder says.
  final int? seq;
  @override
  String toString() => 'Candidate($version at $channel)';
}

/// The change failed; the conversation goes on.
class Failed extends ChatEvent {
  const Failed(this.why);
  final String why;
  @override
  String toString() => 'Failed($why)';
}

/// The person's words as one item. Longer than [maxSay] is refused.
Uint8List encodeSay(String text) {
  if (utf8.encode(text).length > maxSay) {
    throw ArgumentError('over $maxSay bytes: say it in parts');
  }
  return Uint8List.fromList(
    cbor.encode(CborMap({CborString('say'): CborString(text)})),
  );
}

/// An item read as an event; `null` for one with no key this reader
/// knows, which a newer builder may send. One with two known keys is not
/// an event, and ends the conversation, as the rules say.
ChatEvent? readEvent(CborValue item) {
  if (item is! CborMap) {
    throw const FormatException('an item that is not a map');
  }
  final known = <String, CborValue>{};
  for (final MapEntry(:key, :value) in item.entries) {
    if (key is CborString &&
        const {'say', 'step', 'candidate', 'failed'}.contains(key.toString())) {
      known[key.toString()] = value;
    }
  }
  if (known.length > 1) {
    throw FormatException('an event with ${known.keys.join(' and ')}');
  }
  if (known.isEmpty) return null;
  final MapEntry(:key, :value) = known.entries.single;
  String text(CborValue v) => v is CborString
      ? v.toString()
      : throw FormatException('$key is not text');
  switch (key) {
    case 'say':
      return Said(text(value));
    case 'step':
      return Step(text(value));
    case 'failed':
      return Failed(text(value));
    default:
      final c = value.toObject();
      if (c is! Map) {
        throw const FormatException('a candidate that is not a map');
      }
      return Candidate(
        c['version'] as String,
        Digest.of(c['manifest']),
        Digest.of(c['patch']),
        c['channel'] as String,
        previous: c['previous'] as String?,
        seq: cborIntOrNull(c['seq']),
      );
  }
}

/// Splits bytes as they arrive into items, each at most [maxItem] bytes.
/// It finds where an item ends from the CBOR headers, so the bound holds
/// exactly, and [midItem] says whether bytes of an unfinished one are left.
/// Indefinite lengths are refused: the contract's CBOR has none.
class ItemReader {
  var _held = Uint8List(0);

  /// Takes `bytes`; returns the items they complete, in order.
  List<CborValue> add(List<int> bytes) {
    _held = Uint8List.fromList([..._held, ...bytes]);
    final items = <CborValue>[];
    while (true) {
      final end = _end(_held, 0, 0);
      if (end == null) {
        if (_held.length > maxItem) {
          throw const FormatException('an item over 64 KiB');
        }
        return items;
      }
      if (end > maxItem) throw const FormatException('an item over 64 KiB');
      items.add(cbor.decode(_held.sublist(0, end)));
      _held = _held.sublist(end);
    }
  }

  /// Whether some of an item came, and not all of it.
  bool get midItem => _held.isNotEmpty;
}

/// Where the item at `at` in `b` ends, or `null` if `b` stops before it
/// does.
int? _end(Uint8List b, int at, int depth) {
  if (depth > 16) throw const FormatException('items nested too deep');
  if (at >= b.length) return null;
  final major = b[at] >> 5, info = b[at] & 31;
  at++;
  int arg;
  if (info < 24) {
    arg = info;
  } else if (info < 28) {
    final n = 1 << (info - 24);
    if (at + n > b.length) return null;
    arg = 0;
    for (var k = 0; k < n; k++) {
      // Past [maxItem] the value no longer matters: it is refused below.
      arg = arg > maxItem ? arg : arg * 256 + b[at + k];
    }
    at += n;
  } else {
    throw const FormatException('an indefinite or reserved length');
  }
  switch (major) {
    // `b` starts where the item does, so `at + arg` is at least how long
    // it is: a string ends there, and each element takes a byte or more.
    case 2 || 3:
      if (at + arg > maxItem) {
        throw const FormatException('an item over 64 KiB');
      }
      return at + arg <= b.length ? at + arg : null;
    case 4 || 5:
      // A map's entry is two elements.
      final elements = major == 5 ? 2 * arg : arg;
      if (at + elements > maxItem) {
        throw const FormatException('an item over 64 KiB');
      }
      for (var k = 0; k < elements; k++) {
        final next = _end(b, at, depth + 1);
        if (next == null) return null;
        at = next;
      }
      return at;
    case 6:
      return _end(b, at, depth + 1);
    default:
      return at;
  }
}

/// One conversation, open.
class Chat {
  Chat._(this._stream);

  final LinkStream _stream;
  final _reader = ItemReader();
  final _events = StreamController<ChatEvent>();
  bool _finished = false;

  /// Whether the builder ended its side, or the stream broke: the
  /// conversation is over, and its stream freed.
  bool _over = false;

  /// The builder's events, ending when it ends its side, or with an error
  /// when what it sent breaks the rules.
  Stream<ChatEvent> get events => _events.stream;

  /// Opens a conversation through `builder`, a client of [buildApp], on
  /// the app `kind`/`name` that follows `channel`: each change is made to
  /// what the channel points to, and moves it. The builder's refusal is a
  /// [DepotFault]: `busy`, `not_patchable`, `not_found`.
  static Future<Chat> open(
    LinkClient builder,
    String kind,
    String name,
    String channel,
  ) async {
    final LinkStream stream;
    try {
      stream = await builder.open(
        method: 'chat',
        argsCbor: cbor.encode(
          CborValue({'kind': kind, 'name': name, 'channel': channel}),
        ),
      );
    } on LinkError catch (e) {
      if (e.fault == FaultCode.app) throw DepotFault.parse(e.message);
      rethrow;
    }
    final chat = Chat._(stream);
    unawaited(chat._read());
    return chat;
  }

  Future<void> _read() async {
    try {
      while (true) {
        final bytes = await _stream.read(max: maxItem);
        if (bytes.isEmpty) break;
        for (final item in _reader.add(bytes)) {
          final event = readEvent(item);
          if (event != null) _events.add(event);
        }
      }
      if (_reader.midItem) {
        throw const FormatException(
          'the builder stopped in the middle of an item',
        );
      }
    } catch (e) {
      _events.addError(e);
    } finally {
      // Nothing more comes, and nothing more is said: the stream's handle
      // is freed now, not when the garbage collector finalizes it.
      _over = true;
      _stream.dispose();
      await _events.close();
    }
  }

  /// Says `text` to the builder.
  Future<void> say(String text) async {
    if (_over) throw StateError('the conversation has ended');
    await _stream.write(data: encodeSay(text));
  }

  /// Ends the person's side: the builder works through what it was told,
  /// then ends its own.
  Future<void> finish() async {
    if (_finished || _over) return;
    _finished = true;
    await _stream.finish();
  }
}

/// Asks `builder` to take back its move of `channel` from `from` to `to`,
/// which left the channel at `expect`: a page's Undo, which a page that may
/// not move channels itself makes through the builder. Where the channel
/// stands after. The builder's refusal is a [DepotFault]: `channel_moved`
/// if the channel moved since, `not_found` if that was not the builder's
/// last move of it.
Future<({String? previous, int seq})> undoThrough(
  LinkClient builder, {
  required String kind,
  required String name,
  required String channel,
  required String from,
  required String to,
  required int expect,
}) async {
  final Uint8List reply;
  try {
    reply = await builder.call(
      method: 'undo',
      argsCbor: cbor.encode(
        CborValue({
          'kind': kind,
          'name': name,
          'channel': channel,
          'from': from,
          'to': to,
          'expect': expect,
        }),
      ),
    );
  } on LinkError catch (e) {
    if (e.fault == FaultCode.app) throw DepotFault.parse(e.message);
    rethrow;
  }
  final r = cbor.decode(reply).toObject() as Map;
  return (previous: r['previous'] as String?, seq: cborInt(r['seq']));
}
