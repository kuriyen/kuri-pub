{{flutter_js}}
{{flutter_build_config}}

// Fonts for characters Flutter's own lack (CJK, symbols, emoji) come from this
// page's origin, where build.sh puts them, not from Google's font CDN: the
// page talks to no one but its origin and the home's relay. No service worker.
_flutter.loader.load({
  config: { fontFallbackBaseUrl: "fonts/" },
});
