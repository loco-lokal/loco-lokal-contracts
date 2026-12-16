const baseConfigs = require('./tailwind.config.js')

module.exports = {
  ...baseConfigs,
  content: [
    './app/javascript/submission_form/**/*.vue',
    './rust/templates/submit_form/**/*.html',
    './rust/templates/start_form/**/*.html',
    './rust/templates/shared/_html_modal.html',
    './rust/templates/shared/_button_title.html',
    './rust/templates/shared/_attribution.html',
    './rust/templates/scripts/_autosize_field.html',
    './rust/templates/send_submission_email/**/*.html'
  ],
  // Classes the Rails views put in this stylesheet without using them on a template:
  // the signing banner (`banner_html`), listed in a comment of submit_form/show.html.erb,
  // and words of its Ruby code. `assets.py` checks the stylesheet against the Rails one.
  safelist: [
    'bg-yellow-100', 'border-y', 'border-yellow-200', 'transition-transform', 'duration-300',
    'mask', 'compact', 'mt-32'
  ],
  // Used by Rust templates of this layout, but not in the Rails stylesheet, so the pages
  // render as they do on Rails.
  blocklist: ['md:text-3xl', 'my-6']
}
