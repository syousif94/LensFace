import SwiftUI

/// The scripts on the watch: to start and stop, read and change.
struct ScriptsView: View {
    @ObservedObject var model: PhoneModel
    @ObservedObject var scripts: ScriptsModel
    @State private var editing = false

    var body: some View {
        NavigationStack {
            List {
                ForEach(scripts.list.scripts) { script in
                    HStack(spacing: 12) {
                        icon(of: script.name)
                        Button {
                            Task {
                                await scripts.open(script.name)
                                editing = scripts.draft != nil
                            }
                        } label: {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(script.name).foregroundStyle(.primary)
                                if !script.description.isEmpty {
                                    Text(script.description)
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                        .lineLimit(2)
                                }
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        if scripts.list.running == script.name {
                            Button("Stop", role: .destructive) { Task { await scripts.stop() } }
                                .buttonStyle(.bordered)
                                .buttonBorderShape(.capsule)
                        } else {
                            Button("Run") { Task { await scripts.run(named: script.name) } }
                                .buttonStyle(.bordered)
                                .buttonBorderShape(.capsule)
                        }
                    }
                }
                if scripts.list.running != nil || scripts.list.error != nil, !(scripts.list.log.isEmpty && scripts.list.error == nil) {
                    Section(scripts.list.running.map { "\($0) is running" } ?? "Last run") {
                        if let error = scripts.list.error {
                            Text(error).foregroundStyle(.red)
                        }
                        if !scripts.list.log.isEmpty {
                            Text(scripts.list.log.suffix(12).joined(separator: "\n"))
                                .font(.caption.monospaced())
                                .foregroundStyle(.secondary)
                        }
                    }
                }
                if let status = scripts.status {
                    Section { StatusFooter(text: status) }
                }
            }
            .overlay {
                if scripts.list.scripts.isEmpty, scripts.status == nil {
                    ContentUnavailableView("No scripts", systemImage: "curlybraces", description: Text("Ask the watch to write one, or add one here."))
                }
            }
            .navigationTitle("Scripts")
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) {
                    Button {
                        scripts.startNew()
                        editing = true
                    } label: {
                        Label("New Script", systemImage: "plus")
                    }
                }
            }
            .navigationDestination(isPresented: $editing) { ScriptEditor(scripts: scripts) }
            .refreshable { await scripts.refresh() }
            .task {
                // What runs and what it prints changes by itself.
                while !Task.isCancelled {
                    await scripts.refresh()
                    try? await Task.sleep(nanoseconds: 3_000_000_000)
                }
            }
        }
    }

    @ViewBuilder private func icon(of name: String) -> some View {
        if let image = scripts.icons[name] {
            Image(platformImage: image)
                .resizable()
                .frame(width: 40, height: 40)
                .clipShape(RoundedRectangle(cornerRadius: 9, style: .continuous))
        } else {
            Image(systemName: "curlybraces")
                .foregroundStyle(.secondary)
                .frame(width: 40, height: 40)
                .background(Color(.secondarySystemBackground), in: RoundedRectangle(cornerRadius: 9, style: .continuous))
        }
    }
}

/// One script's name, description and code.
struct ScriptEditor: View {
    @ObservedObject var scripts: ScriptsModel
    @Environment(\.dismiss) private var dismiss
    @State private var confirmingDelete = false

    private var draft: Binding<Script> {
        Binding(get: { scripts.draft ?? Script(name: "", description: "", code: "") }, set: { scripts.draft = $0 })
    }

    var body: some View {
        Form {
            Section {
                TextField("Name", text: draft.name)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                TextField("Description", text: draft.description, axis: .vertical)
            }
            Section {
                TextEditor(text: draft.code)
                    .font(.system(.footnote, design: .monospaced))
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .frame(minHeight: 320)
            } header: {
                Text("Code")
            } footer: {
                StatusFooter(text: scripts.compileError ?? scripts.status)
            }
            if scripts.editing != nil {
                Section {
                    Button("Delete Script", role: .destructive) { confirmingDelete = true }
                }
            }
        }
        .navigationTitle(scripts.editing ?? "New Script")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItemGroup(placement: .topBarTrailing) {
                Button("Run") { Task { await scripts.run() } }
                    .disabled(!scripts.canSave)
                Button("Save") { Task { await scripts.save() } }
                    .disabled(!scripts.canSave)
            }
        }
        .confirmationDialog("Delete this script from the watch?", isPresented: $confirmingDelete, titleVisibility: .visible) {
            Button("Delete", role: .destructive) {
                Task {
                    await scripts.delete()
                    if scripts.draft == nil { dismiss() }
                }
            }
        }
    }
}
