import SwiftUI

/// The Scripts section: the scripts on the watch, an editor, and what the running one is doing.
struct ScriptsView: View {
    @ObservedObject var manager: ManagerModel
    @ObservedObject var model: ScriptsModel
    @State private var selection: String?
    @State private var confirmingDelete = false
    /// What the next icon should show, as typed.
    @State private var iconIdea = ""

    var body: some View {
        if manager.connection == nil {
            NeedsWatch(manager: manager, what: "scripts")
        } else {
            VStack(spacing: 0) {
                HSplitView {
                    List(model.list.scripts, selection: $selection) { script in
                        HStack(spacing: 9) {
                            ScriptIcon(image: model.icons[script.name], side: 30)
                            VStack(alignment: .leading, spacing: 3) {
                                HStack(spacing: 6) {
                                    Text(script.name)
                                    if model.list.running == script.name {
                                        Image(systemName: "play.fill")
                                            .font(.caption2)
                                            .foregroundStyle(.green)
                                            .help("Running")
                                            .accessibilityLabel("Running")
                                    }
                                }
                                Text(script.description).font(.caption).foregroundStyle(.secondary).lineLimit(2)
                            }
                        }
                        .padding(.vertical, 3)
                    }
                    .frame(minWidth: 180, idealWidth: 220, maxWidth: 260)

                    VStack(spacing: 0) {
                        if model.draft != nil {
                            editor
                        } else {
                            ContentUnavailableView("Choose a script", systemImage: "curlybraces",
                                                   description: Text("Scripts are small Rhai programs that run on the watch and can use its screen, buttons and sensors. You can also ask the watch to write one."))
                                .frame(maxHeight: .infinity)
                        }
                        activity
                    }
                    .frame(minWidth: 380, maxWidth: .infinity, maxHeight: .infinity)
                }
                StatusLine(text: model.status)
            }
            .toolbar {
                ToolbarItemGroup {
                    Button("New Script", systemImage: "plus") {
                        selection = nil
                        model.startNew()
                    }
                    .help("New script")
                }
                ToolbarItemGroup {
                    Button("Save", systemImage: "square.and.arrow.down") { Task { await model.save() } }
                        .keyboardShortcut("s")
                        .disabled(!model.canSave)
                        .help("Save the script on the watch")
                        .labelStyle(.titleAndIcon)
                    Button("Run", systemImage: "play.fill") { Task { await model.run() } }
                        .keyboardShortcut("r")
                        .disabled(!model.canSave)
                        .help("Save the script, then run it on the watch")
                        .labelStyle(.titleAndIcon)
                    Button("Stop", systemImage: "stop.fill") { Task { await model.stop() } }
                        .keyboardShortcut(".")
                        .disabled(model.list.running == nil)
                        .help("Stop the running script")
                        .labelStyle(.titleAndIcon)
                    Button("Delete", systemImage: "trash") {
                        if model.editing == nil { model.draft = nil } else { confirmingDelete = true }
                    }
                    .disabled(model.draft == nil)
                    .help("Delete the script")
                    .labelStyle(.titleAndIcon)
                }
            }
            // Read every two seconds while the section shows, to follow the running script.
            .task {
                while !Task.isCancelled {
                    await model.refresh()
                    try? await Task.sleep(nanoseconds: 2_000_000_000)
                }
            }
            .onChange(of: selection) { _, name in
                iconIdea = ""
                Task { await model.open(name) }
            }
            .onChange(of: model.editing) { _, name in if name != nil { selection = name } }
            .confirmationDialog("Delete the script “\(model.editing ?? "")”?", isPresented: $confirmingDelete) {
                Button("Delete", role: .destructive) {
                    selection = nil
                    Task { await model.delete() }
                }
                Button("Cancel", role: .cancel) {}
            }
        }
    }

    private var editor: some View {
        let draft = Binding(get: { model.draft ?? Script(name: "", description: "", code: "") }, set: { model.draft = $0 })
        return VStack(spacing: 0) {
            EditorFields(name: draft.name, description: draft.description, namePrompt: "Name", descriptionPrompt: "What the script does") {
                if model.editing != nil { iconRow }
            }
            CodeEditor(text: draft.code, failed: model.compileError != nil)
            if let error = model.compileError {
                Label {
                    Text(error).font(.system(.callout, design: .monospaced)).textSelection(.enabled)
                } icon: {
                    Image(systemName: "xmark.octagon.fill")
                }
                .foregroundStyle(.red)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 16)
                .padding(.vertical, 8)
                .background(.red.opacity(0.08))
            }
        }
    }

    /// The icon of the script being edited, and a way to have the watch draw another.
    private var iconRow: some View {
        VStack(alignment: .leading, spacing: 4) {
            iconControls
            if let error = model.list.icons.error, !model.drawingIcon, model.list.icons.model {
                Text(error).font(.caption).foregroundStyle(.red).textSelection(.enabled)
            }
        }
    }

    private var iconControls: some View {
        HStack(spacing: 10) {
            ScriptIcon(image: model.editing.flatMap { model.icons[$0] }, side: 40)
            if !model.list.icons.model {
                Text("To give scripts icons, choose an image model under Models on the watch's setup page.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            } else if model.drawingIcon {
                ProgressView().controlSize(.small)
                Text("The watch is drawing an icon. It takes a minute or two, and waits for a chat to end.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            } else {
                TextField("Icon", text: $iconIdea, prompt: Text("What the icon shows (optional)"))
                    .textFieldStyle(.roundedBorder)
                    .labelsHidden()
                    .frame(maxWidth: 280)
                    .onSubmit { Task { await model.drawIcon(of: iconIdea) } }
                Button("New Icon") { Task { await model.drawIcon(of: iconIdea) } }
                    .help("Have the watch draw a new icon for this script")
            }
            Spacer(minLength: 0)
        }
    }

    /// The running script, the last error, and the lines the script printed.
    private var activity: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                if let running = model.list.running {
                    Image(systemName: "play.fill").foregroundStyle(.green)
                    Text("Running “\(running)”")
                } else {
                    Image(systemName: "stop.fill").foregroundStyle(.tertiary)
                    Text("Nothing is running").foregroundStyle(.secondary)
                }
                Spacer()
            }
            .font(.callout)
            if let error = model.list.error, !error.isEmpty {
                Text(error).font(.system(.callout, design: .monospaced)).foregroundStyle(.red).textSelection(.enabled)
            }
            if !model.list.log.isEmpty {
                ScrollView {
                    Text(model.list.log.joined(separator: "\n"))
                        .font(.system(.caption, design: .monospaced))
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .frame(maxHeight: 110)
                .defaultScrollAnchor(.bottom)
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
        .background(.bar)
        .overlay(alignment: .top) { Divider() }
    }
}

/// A script's icon, or a plain tile for a script without one.
struct ScriptIcon: View {
    var image: NSImage?
    var side: CGFloat

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: side * 0.23, style: .continuous)
        Group {
            if let image {
                Image(nsImage: image).resizable().interpolation(.high)
            } else {
                shape.fill(.quaternary)
                    .overlay {
                        Image(systemName: "curlybraces")
                            .font(.system(size: side * 0.42, weight: .medium))
                            .foregroundStyle(.secondary)
                    }
            }
        }
        .frame(width: side, height: side)
        .clipShape(shape)
        .accessibilityHidden(true)
    }
}
