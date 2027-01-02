import SwiftUI

/// What the watch's assistant was taught: to read, change, add and remove.
struct SkillsView: View {
    @ObservedObject var model: PhoneModel
    @ObservedObject var skills: SkillsModel
    @State private var editing = false

    var body: some View {
        NavigationStack {
            List {
                ForEach(skills.skills) { skill in
                    Button {
                        Task {
                            await skills.open(skill.name)
                            editing = skills.draft != nil
                        }
                    } label: {
                        HStack {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(skill.name).foregroundStyle(.primary)
                                if !skill.description.isEmpty {
                                    Text(skill.description)
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                        .lineLimit(2)
                                }
                            }
                            Spacer()
                            if skill.builtin {
                                Text("Built in")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                            Image(systemName: "chevron.right")
                                .font(.footnote.weight(.semibold))
                                .foregroundStyle(.tertiary)
                        }
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                }
                if let status = skills.status {
                    Section { StatusFooter(text: status) }
                }
            }
            .overlay {
                if skills.skills.isEmpty, skills.status == nil {
                    ContentUnavailableView("No skills", systemImage: "lightbulb", description: Text("Teach the watch something, or add a skill here."))
                }
            }
            .navigationTitle("Skills")
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) {
                    Button {
                        skills.startNew()
                        editing = true
                    } label: {
                        Label("New Skill", systemImage: "plus")
                    }
                }
            }
            .navigationDestination(isPresented: $editing) { SkillEditor(skills: skills) }
            .refreshable { await skills.refresh() }
            .task { await skills.refresh() }
        }
    }
}

/// One skill's name, description and instructions. A built-in one can only be read.
struct SkillEditor: View {
    @ObservedObject var skills: SkillsModel
    @Environment(\.dismiss) private var dismiss
    @State private var confirmingDelete = false

    private var draft: Binding<Skill> {
        Binding(get: { skills.draft ?? Skill(name: "", description: "", instructions: "") }, set: { skills.draft = $0 })
    }

    var body: some View {
        let builtin = skills.draft?.builtin == true
        Form {
            Section {
                TextField("Name", text: draft.name)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                TextField("Description", text: draft.description, axis: .vertical)
            } footer: {
                Text(builtin ? "This skill is built into the watch and cannot be changed." : "A name is lowercase letters, digits and dashes, at most 24.")
            }
            .disabled(builtin)
            Section {
                TextEditor(text: draft.instructions)
                    .frame(minHeight: 280)
                    .disabled(builtin)
            } header: {
                Text("Instructions")
            } footer: {
                StatusFooter(text: skills.status)
            }
            if skills.editing != nil, !builtin {
                Section {
                    Button("Delete Skill", role: .destructive) { confirmingDelete = true }
                }
            }
        }
        .navigationTitle(skills.editing ?? "New Skill")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Button("Save") { Task { await skills.save() } }
                    .disabled(!skills.canSave)
            }
        }
        .confirmationDialog("Delete this skill from the watch?", isPresented: $confirmingDelete, titleVisibility: .visible) {
            Button("Delete", role: .destructive) {
                Task {
                    await skills.delete()
                    if skills.draft == nil { dismiss() }
                }
            }
        }
    }
}
