// An app version's facts and files, each with a button that downloads it to
// this device: drawn in the depot's view and in the patch tab's Apps. The
// model is `download.dart`.

import 'package:flutter/material.dart';

import 'depot.dart';
import 'download.dart';
import 'front.dart' show size;

class AppFiles extends StatelessWidget {
  const AppFiles({
    super.key,
    required this.manifest,
    required this.downloads,
    required this.depot,
  });

  final Manifest manifest;
  final Downloads downloads;
  final Depot depot;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: downloads,
    builder: (context, _) {
      final scheme = Theme.of(context).colorScheme;
      final muted = TextStyle(color: scheme.outline);
      final meta = manifest.meta.keys.toList()..sort();
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (meta.isNotEmpty) ...[
            Table(
              columnWidths: const {0: IntrinsicColumnWidth()},
              children: [
                for (final k in meta)
                  TableRow(
                    children: [
                      Padding(
                        padding: const EdgeInsets.only(right: 12, bottom: 2),
                        child: Text(k, style: muted),
                      ),
                      SelectableText(manifest.meta[k]!),
                    ],
                  ),
              ],
            ),
            const SizedBox(height: 12),
          ],
          for (final f in manifest.files)
            _FileRow(
              file: f,
              state: downloads.of(f),
              onDownload: () => downloads.start(depot, f),
            ),
        ],
      );
    },
  );
}

class _FileRow extends StatelessWidget {
  const _FileRow({
    required this.file,
    required this.state,
    required this.onDownload,
  });

  final FileEntry file;
  final FileDownload? state;
  final VoidCallback onDownload;

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    final muted = TextStyle(color: scheme.outline);
    final d = state;
    final running = d?.running ?? false;
    return Padding(
      padding: const EdgeInsets.only(bottom: 12),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            children: [
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(file.path, overflow: TextOverflow.ellipsis),
                    Text(size(file.size), style: muted),
                  ],
                ),
              ),
              const SizedBox(width: 8),
              FilledButton.icon(
                icon: const Icon(Icons.download, size: 18),
                label: const Text('Download'),
                onPressed: running ? null : onDownload,
              ),
            ],
          ),
          if (d != null && running) ...[
            const SizedBox(height: 6),
            LinearProgressIndicator(
              value: file.size == 0 ? null : d.got / file.size,
            ),
            const SizedBox(height: 2),
            Text('${size(d.got)} of ${size(file.size)}', style: muted),
          ],
          if (d != null && d.saved)
            Padding(
              padding: const EdgeInsets.only(top: 4),
              child: Text(
                'Downloaded and checked: ${fileName(file.path)}',
                style: muted,
              ),
            ),
          if (d?.error case final error?)
            Padding(
              padding: const EdgeInsets.only(top: 4),
              child: SelectableText(
                error,
                style: TextStyle(color: scheme.error),
              ),
            ),
        ],
      ),
    );
  }
}
