# frozen_string_literal: true

# Prepares template_settings.py (run through `bin/rails runner`): a user with a known
# password in the first user's account, templates with one, two and three parties (and
# three with a set order), and a template of another account. The templates are reused and
# put back into their seeded state on every run. Prints one JSON object.

def party(name)
  { 'name' => name, 'uuid' => SecureRandom.uuid }
end

def field(submitter, name, type, **extra)
  { 'uuid' => SecureRandom.uuid, 'submitter_uuid' => submitter['uuid'], 'name' => name, 'type' => type,
    'required' => true, 'areas' => [] }.merge(extra.transform_keys(&:to_s))
end

def template_for(user, name)
  user.account.templates.find_by(name:) ||
    Template.create!(account: user.account, author: user, name:,
                     folder: TemplateFolders.find_or_create_by_name(user, 'Parity / Settings'))
end

def seed_one(user)
  template = template_for(user, 'Parity Settings One')
  first = template.submitters.first || party('First Party')
  template.update!(submitters: [first], fields: [field(first, 'Name', 'text')], preferences: {},
                   archived_at: nil, shared_link: false)
  template
end

def seed_two(user)
  template = template_for(user, 'Parity Settings Two')
  first, second = template.submitters.size == 2 ? template.submitters : [party('Seller'), party('Buyer & Co')]
  first['email'] = 'seller@example.com'
  template.update!(
    submitters: [first, second.except('email')],
    fields: [field(first, 'Name', 'text'), field(first, '', 'signature'),
             field(second, 'Company <Ltd>', 'text', prefillable: true, readonly: true),
             field(second, 'Amount', 'number'), field(second, 'Notes', 'image')],
    preferences: { 'bcc_completed' => 'bcc@example.com', 'request_email_subject' => 'Sign <now> & "quickly"',
                   'request_email_body' => "<p>Hello {submitter.link}</p>\n<b>bold</b>",
                   'default_expire_at_duration' => 'specified_date',
                   'default_expire_at' => '2027-03-04T05:06:00.000Z',
                   'completed_message' => { 'title' => 'Done', 'body' => "Thanks\n<you>" },
                   'require_email_2fa' => true, 'documents_copy_email_enabled' => false,
                   'completed_notification_email_attach_audit' => false, 'submitters_order' => 'preserved' },
    archived_at: nil, shared_link: true
  )
  template
end

PARTY_ORDERS = [0, 0, 1].freeze

def seed_three(user, name, ordered)
  template = template_for(user, name)
  parties = template.submitters.size == 3 ? template.submitters : [party('A'), party('B'), party('Viewer')]
  parties = parties.each_with_index.map do |p, i|
    p = p.except('order', 'invite_by_uuid', 'linked_to_uuid', 'invite_via_field_uuid', 'is_requester')
    p['order'] = PARTY_ORDERS[i] if ordered
    p
  end
  parties[1]['invite_by_uuid'] = parties[0]['uuid'] unless ordered
  parties[2]['linked_to_uuid'] = parties[0]['uuid'] if ordered
  parties[0]['is_requester'] = true if ordered
  template.update!(
    submitters: parties,
    fields: [field(parties[0], 'Email', 'text'), field(parties[1], 'Date', 'date'),
             field(parties[1], 'Choice', 'select', prefillable: true)],
    preferences: { 'submitters' => [{ 'uuid' => parties[1]['uuid'], 'request_email_subject' => 'For B',
                                      'request_email_body' => 'Body for B' }],
                   'invitation_view_email_subject' => 'View it' },
    archived_at: nil
  )
  template
end

def other_template
  account = Account.find_or_create_by!(name: 'Parity Settings Other')
  user = account.users.find_or_initialize_by(email: 'parity-settings-other@example.com')
  user.assign_attributes(first_name: 'Other', last_name: 'Owner', role: 'admin', password: SecureRandom.hex)
  user.save!

  account.templates.find_by(name: 'Parity Settings Other') ||
    Template.create!(account:, author: user, name: 'Parity Settings Other',
                     folder: TemplateFolders.find_or_create_by_name(user, 'Default'))
end

account = User.order(:id).first.account
user = account.users.find_or_initialize_by(email: 'parity-settings@example.com')
user.assign_attributes(first_name: 'Parity', last_name: 'Settings', role: 'admin',
                       password: 'parity-settings-password', archived_at: nil)
user.save!

puts JSON.generate(email: user.email, password: 'parity-settings-password',
                   one: seed_one(user).id, two: seed_two(user).id,
                   three: seed_three(user, 'Parity Settings Three', false).id,
                   three_ordered: seed_three(user, 'Parity Settings Three Ordered', true).id,
                   other: other_template.id)
