// The builder as the front end sees it: a conversation on one version
// (docs/builder.md, "The conversation"), opened as `chat` on the Kuri Link
// app `pub-build`. The person's words go out as items `{say}`; the
// builder's events come back as items of their own, a CBOR sequence each
// way.

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:cbor/cbor.dart';
import 'package:kuri_link/kuri_link.dart';

import 'depot.dart';

/// Kuri Link's name for the builder's application (`kuri_pub::chat::APP`).
const buildApp = 'pub-build';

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
  const Candidate(this.version, this.manifest, this.patch, this.channel);
  final String version;
  final Digest manifest;
  final Digest patch;
  final String channel;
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
      );
  }
}

/// Splits bytes as they arrive into items. The decoder does not say how
/// much of what came is still waiting after the last whole item, so the
/// bound is on what comes without completing one: more than [maxItem] is
/// refused. An item can thus be up to one read larger before it is caught;
/// the builder writes none over [maxItem].
class ItemReader {
  final _items = <CborValue>[];
  late final ByteConversionSink _sink = cbor.decoder.startChunkedConversion(
    _Collect(_items),
  );
  int _waiting = 0;

  /// Takes `bytes`; returns the items they complete, in order.
  List<CborValue> add(List<int> bytes) {
    _sink.add(bytes);
    final done = [..._items];
    _items.clear();
    _waiting = done.isEmpty ? _waiting + bytes.length : 0;
    if (_waiting > maxItem) {
      throw const FormatException('more than 64 KiB without a whole item');
    }
    return done;
  }
}

class _Collect implements Sink<CborValue> {
  _Collect(this.items);
  final List<CborValue> items;
  @override
  void add(CborValue data) => items.add(data);
  @override
  void close() {}
}

/// One conversation, open.
class Chat {
  Chat._(this._stream);

  final LinkStream _stream;
  final _reader = ItemReader();
  final _events = StreamController<ChatEvent>();
  bool _finished = false;

  /// The builder's events, ending when it ends its side, or with an error
  /// when what it sent breaks the rules.
  Stream<ChatEvent> get events => _events.stream;

  /// Opens a conversation on a version through `builder`, a client of
  /// [buildApp]. The builder's refusal is a [DepotFault]: `busy`,
  /// `not_patchable`, `not_found`.
  static Future<Chat> open(
    LinkClient builder,
    String kind,
    String name,
    String version,
  ) async {
    final LinkStream stream;
    try {
      stream = await builder.open(
        method: 'chat',
        argsCbor: cbor.encode(
          CborValue({'kind': kind, 'name': name, 'version': version}),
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
    } catch (e) {
      _events.addError(e);
    } finally {
      await _events.close();
    }
  }

  /// Says `text` to the builder.
  Future<void> say(String text) => _stream.write(data: encodeSay(text));

  /// Ends the person's side: the builder works through what it was told,
  /// then ends its own.
  Future<void> finish() async {
    if (_finished) return;
    _finished = true;
    await _stream.finish();
  }
}
