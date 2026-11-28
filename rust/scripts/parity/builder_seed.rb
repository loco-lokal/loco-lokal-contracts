# frozen_string_literal: true

# Prepares builder.py (run through `bin/rails runner` after seed.rb): a user who signs in
# with a known password, in the first user's account, two-party and one-party copies of
# the "Parity NDA" template (Templates::Clone with its documents), and a template of
# another account. Idempotent: the copies are reused. Prints one JSON object:
# `{ "email":, "password":, "user_id":, "template_id":, "single_id":, "other_template_id": }`.

account = User.order(:id).first.account
user = account.users.find_or_initialize_by(email: 'parity-builder@example.com')
user.assign_attributes(first_name: 'Parity', last_name: 'Builder', role: 'admin',
                       password: 'parity-builder-password', archived_at: nil)
user.save!

base = account.templates.find_by!(name: 'Parity NDA')

def copy(base, user, name)
  user.account.templates.find_by(name:, archived_at: nil) ||
    Template.transaction do
      template = Templates::Clone.call(base, author: user, name:)
      template.save!
      Templates::CloneAttachments.call(template:, original_template: base)
      template
    end
end

template = copy(base, user, 'Parity Builder')
single = copy(base, user, 'Parity Builder Single')
if single.submitters.size > 1
  first = single.submitters.first
  single.update!(submitters: [first], fields: single.fields.select { |f| f['submitter_uuid'] == first['uuid'] })
end

other_account = Account.find_or_create_by!(name: 'Parity Builder Other')
other_user = other_account.users.find_or_initialize_by(email: 'parity-builder-other@example.com')
other_user.assign_attributes(first_name: 'Other', last_name: 'Owner', role: 'admin', password: SecureRandom.hex)
other_user.save!
other = other_account.templates.find_by(name: 'Parity Builder Other') ||
        Template.create!(account: other_account, author: other_user, name: 'Parity Builder Other',
                         folder: TemplateFolders.find_or_create_by_name(other_user, 'Default'))

puts JSON.generate(email: user.email, password: 'parity-builder-password', user_id: user.id,
                   account_id: account.id, template_id: template.id, single_id: single.id,
                   other_template_id: other.id)
