const baseConfigs = require('./tailwind.config.js')

module.exports = {
  ...baseConfigs,
  content: [
    './app/javascript/**/*.{js,vue}',
    './app/views/icons/*.erb',
    './rust/templates/**/*.html',
    // Rust code that writes class names into pages.
    './rust/crates/server/src/settings/{api_tokens,profile,users}.rs',
    './rust/crates/server/src/signing/{pages,preview,start_form}.rs',
    './rust/crates/server/src/submissions/mod.rs'
  ],
  // Classes that are set from code, as Rails' shared/_classes.html.erb listed them.
  safelist: [
    'stats', 'stat', 'stat-figure', 'stat-title', 'stat-value', 'text-accent', 'w-fit',
    'hover:bg-white', 'dropdown-open', 'border-base-content/30', 'before:border-base-content/30',
    'order-1', 'order-2', 'order-3', 'order-4', 'order-5', 'lg:inline', 'lg:hidden',
    'badge-info', 'badge-success', 'badge-warning', 'badge-error'
  ]
}
