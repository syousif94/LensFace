import SwiftUI

/// The Skills section: the skills on the watch, and an editor for the chosen one.
struct SkillsView: View {
    @ObservedObject var manager: ManagerModel
    @ObservedObject var model: SkillsModel
    @State private var selection: String?
    @State private var confirmingDelete = false

    var body: some View {
        if manager.connection == nil {
            NeedsWatch(manager: manager, what: "skills")
        } else {
            VStack(spacing: 0) {
                HSplitView {
                    List(model.skills, selection: $selection) { skill in
                        VStack(alignment: .leading, spacing: 3) {
                            HStack(spacing: 6) {
                                Text(skill.name)
                                if skill.builtin {
                                    Image(systemName: "lock.fill")
                                        .font(.caption2)
                                        .foregroundStyle(.secondary)
                                        .help("Built in")
                                        .accessibilityLabel("Built in")
                                }
                            }
                            Text(skill.description).font(.caption).foregroundStyle(.secondary).lineLimit(2)
                        }
                        .padding(.vertical, 3)
                    }
                    .frame(minWidth: 180, idealWidth: 220, maxWidth: 260)

                    Group {
                        if model.draft != nil {
                            editor
                        } else {
                            ContentUnavailableView("Choose a skill", systemImage: "lightbulb",
                                                   description: Text("A skill is a set of instructions the watch's agent follows when a request calls for it. You can also ask the watch to make one."))
                        }
                    }
                    .frame(minWidth: 360, maxWidth: .infinity, maxHeight: .infinity)
                }
                StatusLine(text: model.status)
            }
            .toolbar {
                ToolbarItemGroup {
                    Button("New Skill", systemImage: "plus") {
                        selection = nil
                        model.startNew()
                    }
                    .help("New skill")
                    Button("Refresh", systemImage: "arrow.clockwise") { Task { await model.refresh() } }
                        .help("Read the skills from the watch")
                }
                ToolbarItemGroup {
                    Button("Save", systemImage: "square.and.arrow.down") { Task { await model.save() } }
                        .keyboardShortcut("s")
                        .disabled(!model.canSave)
                        .help("Save the skill on the watch")
                        .labelStyle(.titleAndIcon)
                    Button("Delete", systemImage: "trash") {
                        if model.editing == nil { model.draft = nil } else { confirmingDelete = true }
                    }
                    .disabled(model.draft == nil || model.draft?.builtin == true)
                    .help("Delete the skill")
                    .labelStyle(.titleAndIcon)
                }
            }
            .task { await model.refresh() }
            .onChange(of: selection) { _, name in Task { await model.open(name) } }
            .onChange(of: model.editing) { _, name in if name != nil { selection = name } }
            .confirmationDialog("Delete the skill “\(model.editing ?? "")”?", isPresented: $confirmingDelete) {
                Button("Delete", role: .destructive) {
                    selection = nil
                    Task { await model.delete() }
                }
                Button("Cancel", role: .cancel) {}
            }
        }
    }

    private var editor: some View {
        let draft = Binding(get: { model.draft ?? Skill(name: "", description: "", instructions: "") }, set: { model.draft = $0 })
        let builtin = draft.wrappedValue.builtin
        let badName = !draft.wrappedValue.name.isEmpty && !Skill.isValid(name: draft.wrappedValue.name)
        return VStack(spacing: 0) {
            EditorFields(name: draft.name, description: draft.description,
                         namePrompt: "lowercase-letters-and-dashes", descriptionPrompt: "When the agent should use this skill", disabled: builtin) {
                if builtin {
                    Label("Built-in skills cannot be changed.", systemImage: "lock.fill")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                } else if badName {
                    Label("A name is lowercase letters, digits and dashes, at most 24.", systemImage: "exclamationmark.triangle.fill")
                        .font(.callout)
                        .foregroundStyle(.red)
                }
            }
            CodeEditor(text: draft.instructions)
                .disabled(builtin)
        }
    }
}
