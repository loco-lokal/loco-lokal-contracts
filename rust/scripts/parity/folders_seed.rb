# frozen_string_literal: true

# Prepares folders.py (run through `bin/rails runner` after seed.rb): a user who signs in
# with a known password, in an account of its own, with the "Parity NDA" template cloned
# into nested folders, an archived template with archived submissions, and a template of
# another account. Idempotent: everything is reused. Prints one JSON object.

base = Template.find_by!(name: 'Parity NDA')

account = Account.find_or_create_by!(name: 'Parity Folders') do |a|
  a.timezone = 'UTC'
  a.locale = 'en-US'
end
user = account.users.find_or_initialize_by(email: 'parity-folders@example.com')
user.assign_attributes(first_name: 'Parity', last_name: 'Folders', role: 'admin',
                       password: 'parity-folders-password', archived_at: nil)
user.save!

def copy(base, user, name, folder_name)
  user.account.templates.find_by(name:) ||
    Template.transaction do
      template = Templates::Clone.call(base, author: user, name:, folder_name:)
      template.save!
      Templates::CloneAttachments.call(template:, original_template: base)
      template
    end
end

templates = {
  'root' => copy(base, user, 'Parity Folders Root', 'Default'),
  'parent' => copy(base, user, 'Parity Folders Parent', 'Parity Parent'),
  'sub' => copy(base, user, 'Parity Folders Sub', 'Parity Parent / Parity Sub'),
  'sub2' => copy(base, user, 'Parity Folders Sub Two', 'Parity Parent / Parity Sub Two'),
  'other_folder' => copy(base, user, 'Parity Folders Other', 'Parity Other Folder'),
  'archived' => copy(base, user, 'Parity Folders Archived', 'Parity Archive Folder'),
  'single' => copy(base, user, 'Parity Folders Single', 'Default')
}

single = templates['single']
if single.submitters.size > 1
  first = single.submitters.first
  single.update!(submitters: [first], fields: single.fields.select { |f| f['submitter_uuid'] == first['uuid'] })
end

archived = templates['archived']
if archived.submissions.empty?
  2.times do |i|
    submission = archived.submissions.create!(account:, created_by_user: user, source: :invite,
                                              template_submitters: archived.submitters,
                                              archived_at: i.zero? ? Time.current : nil)
    archived.submitters.each_with_index do |s, index|
      submission.submitters.create!(account:, uuid: s['uuid'], email: "folders-#{i}-#{index}@example.com",
                                    name: "Folder Signer #{i}-#{index}")
    end
  end
end
archived.update!(archived_at: Time.current) if archived.archived_at.nil?
archived.submissions.each do |submission|
  SearchEntries.reindex_record(submission)
  submission.submitters.each { |submitter| SearchEntries.reindex_record(submitter) }
end

empty_folder = account.template_folders.find_or_create_by!(name: 'Parity Empty Folder', author: user)

# More subfolders of "Parity Parent" (seven in all), each with a template without documents,
# and templates with underscores, accesses and another author.
5.times do |i|
  name = "Parity Folders Extra_#{i}"
  next if account.templates.exists?(name:)

  Template.create!(account:, author: user, name:,
                   folder: TemplateFolders.find_or_create_by_name(user, "Parity Parent / Parity Extra #{i}"))
end
author = account.users.find_or_initialize_by(email: 'parity-folders-author+x@example.com')
author.assign_attributes(role: 'admin', password: SecureRandom.hex, first_name: nil, last_name: nil)
author.save!
unless account.templates.exists?(name: 'Parity Folders By Other Author')
  Template.create!(account:, author:, name: 'Parity Folders By Other Author',
                   folder: TemplateFolders.find_or_create_by_name(user, 'Parity Parent'))
end

other_account = Account.find_or_create_by!(name: 'Parity Folders Other Account') do |a|
  a.timezone = 'UTC'
  a.locale = 'en-US'
end
other_user = other_account.users.find_or_initialize_by(email: 'parity-folders-other@example.com')
other_user.assign_attributes(first_name: 'Other', last_name: 'Owner', role: 'admin', password: SecureRandom.hex)
other_user.save!
other = other_account.templates.find_by(name: 'Parity Folders Foreign') ||
        Template.create!(account: other_account, author: other_user, name: 'Parity Folders Foreign',
                         folder: TemplateFolders.find_or_create_by_name(other_user, 'Foreign Folder'))

puts JSON.generate(
  email: user.email, password: 'parity-folders-password', user_id: user.id, account_id: account.id,
  templates: templates.transform_values(&:id),
  folders: {
    default: account.default_template_folder.id,
    parent: templates['parent'].folder_id,
    sub: templates['sub'].folder_id,
    sub2: templates['sub2'].folder_id,
    empty: empty_folder.id
  },
  other_template_id: other.id, other_folder_id: other.folder_id
)
