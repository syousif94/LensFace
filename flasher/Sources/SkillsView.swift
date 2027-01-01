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
                        VStack(alignment: .leading, spacing: 2) {
                            HStack {
                                Text(skill.name)
                                if skill.builtin {
                                    Text("Built in").font(.caption2).foregroundStyle(.secondary)
                                }
                            }
                            Text(skill.description).font(.caption).foregroundStyle(.secondary).lineLimit(2)
                        }
                        .padding(.vertical, 2)
                    }
                    .frame(minWidth: 180, idealWidth: 220, maxWidth: 320)

                    Group {
                        if model.draft != nil {
                            editor
                        } else {
                            ContentUnavailableView("Choose a skill", systemImage: "lightbulb",
                                                   description: Text("A skill is a set of instructions the watch's agent follows when a request calls for it. You can also ask the watch to make one."))
                        }
                    }
                    .frame(minWidth: 340, maxWidth: .infinity, maxHeight: .infinity)
                }
                StatusLine(text: model.status)
            }
            .toolbar {
                ToolbarItemGroup {
                    Button("New", systemImage: "plus") {
                        selection = nil
                        model.startNew()
                    }
                    Button("Refresh", systemImage: "arrow.clockwise") { Task { await model.refresh() } }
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
        return VStack(alignment: .leading, spacing: 10) {
            TextField("Name", text: draft.name, prompt: Text("lowercase-letters-and-dashes"))
            TextField("Description", text: draft.description, prompt: Text("When the agent should use this skill"))
            Text("Instructions").font(.caption).foregroundStyle(.secondary)
            TextEditor(text: draft.instructions)
                .font(.body)
                .scrollContentBackground(.hidden)
                .padding(6)
                .background(.background, in: RoundedRectangle(cornerRadius: 6))
                .overlay(RoundedRectangle(cornerRadius: 6).stroke(.separator))
            HStack {
                if builtin {
                    Text("Built-in skills cannot be changed.").font(.caption).foregroundStyle(.secondary)
                } else if !draft.wrappedValue.name.isEmpty, !Skill.isValid(name: draft.wrappedValue.name) {
                    Text("A name is lowercase letters, digits and dashes, at most 24.").font(.caption).foregroundStyle(.red)
                }
                Spacer()
                Button("Delete", role: .destructive) {
                    if model.editing == nil { model.draft = nil } else { confirmingDelete = true }
                }
                .disabled(builtin)
                Button("Save") { Task { await model.save() } }
                    .buttonStyle(.borderedProminent)
                    .keyboardShortcut("s")
                    .disabled(!model.canSave)
            }
        }
        .textFieldStyle(.roundedBorder)
        .padding(14)
    }
}
