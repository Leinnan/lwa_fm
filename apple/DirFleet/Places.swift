import App
import SwiftUI

/// Archives and servers: the dialogs that ask for an archive's password,
/// name a new archive, connect to a server and check its key.

/// Asks for the password an archive needs; listing, opening or extracting
/// goes on once it is given.
struct ArchivePasswordSheet: View {
    let core: Core
    let prompt: PasswordView
    @State private var password = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("\"\(prompt.archive)\" needs a password").font(.headline)
            SecureField("Password", text: $password)
                .textFieldStyle(.roundedBorder)
                .onSubmit(submit)
            if prompt.wrong {
                Text("That password didn't open it.").foregroundStyle(.red).font(.callout)
            }
            Text("It is kept while DirFleet runs, and nowhere else.")
                .font(.caption)
                .foregroundStyle(.secondary)
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { core.update(.cancelArchivePassword) }
                    .keyboardShortcut(.cancelAction)
                Button("Open", action: submit)
                    .keyboardShortcut(.defaultAction)
                    .disabled(password.isEmpty)
            }
        }
        .padding()
        .frame(width: 360)
    }

    private func submit() {
        guard !password.isEmpty else { return }
        core.update(.submitArchivePassword(password: Secret(text: password)))
        password = ""
    }
}

/// Compress: the selection becomes an archive beside it, named here.
struct CompressSheet: View {
    let core: Core
    let tab: UInt32
    let compress: CompressView
    @State private var name: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(compress.count == 1 ? "Compress 1 Item" : "Compress \(compress.count) Items").font(.headline)
            TextField("Name", text: Binding(
                get: { name ?? compress.name },
                set: {
                    name = $0
                    core.update(.setCompress(tab: tab, name: $0, format: compress.format))
                }
            ))
            .textFieldStyle(.roundedBorder)
            .onSubmit { if compress.error.isEmpty { core.update(.applyCompress(tab: tab)) } }
            Picker("Format", selection: Binding(
                get: { compress.format },
                set: { core.update(.setCompress(tab: tab, name: name ?? compress.name, format: $0)) }
            )) {
                ForEach(compress.formats, id: \.label) { choice in
                    Text(choice.label).tag(choice.format)
                }
            }
            Text(compress.error.isEmpty ? compress.fileName : compress.error)
                .font(.callout)
                .foregroundStyle(compress.error.isEmpty ? Color.secondary : Color.red)
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { core.update(.cancelCompress(tab: tab)) }
                    .keyboardShortcut(.cancelAction)
                Button("Compress") { core.update(.applyCompress(tab: tab)) }
                    .keyboardShortcut(.defaultAction)
                    .disabled(!compress.error.isEmpty)
            }
        }
        .padding()
        .frame(width: 380)
    }
}

/// Connect to Server: SFTP, FTP, WebDAV or S3. Saved without the
/// password, which goes to the keychain only when asked.
struct ConnectSheet: View {
    let core: Core
    let connect: ConnectView
    @State private var fields: ConnectFields?
    @State private var secret = ""
    @State private var remember = false

    private var current: ConnectFields { fields ?? connect.fields }

    private func binding<T>(_ key: WritableKeyPath<ConnectFields, T>) -> Binding<T> {
        Binding(
            get: { current[keyPath: key] },
            set: { value in
                var changed = current
                changed[keyPath: key] = value
                fields = changed
                core.update(.setConnect(fields: changed))
            }
        )
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(connect.title).font(.headline)
            Form {
                Picker("Kind", selection: binding(\.scheme)) {
                    ForEach(connect.schemes, id: \.label) { choice in
                        Text(choice.label).tag(choice.scheme)
                    }
                }
                TextField("Name", text: binding(\.name), prompt: Text("Shown in the sidebar"))
                if current.scheme == .s3 {
                    TextField("Bucket", text: binding(\.bucket))
                    TextField("Region", text: binding(\.region), prompt: Text("us-east-1"))
                    TextField("Endpoint", text: binding(\.host), prompt: Text("Empty for AWS"))
                    TextField("Access key", text: binding(\.user))
                } else {
                    TextField("Server", text: binding(\.host))
                    TextField("Port", text: binding(\.port), prompt: Text("Usual"))
                    TextField("User", text: binding(\.user))
                }
                TextField("Folder", text: binding(\.root), prompt: Text("/"))
                if current.scheme == .ftp || current.scheme == .dav {
                    Toggle("Encrypted (TLS)", isOn: binding(\.secure))
                }
                if current.scheme == .sftp {
                    LabeledContent("Key file") {
                        HStack {
                            TextField("Key file", text: binding(\.keyFile), prompt: Text("None: log in with a password"))
                                .labelsHidden()
                            Button("Choose…") {
                                Task {
                                    if let file = await OpenPanelPicker().pickFile(title: "Private key") {
                                        binding(\.keyFile).wrappedValue = file
                                    }
                                }
                            }
                        }
                    }
                }
                SecureField(secretLabel, text: $secret)
                Toggle("Remember in the keychain", isOn: $remember)
            }
            .formStyle(.grouped)
            .disabled(connect.busy)
            if !connect.error.isEmpty {
                Text(connect.error).foregroundStyle(.red).font(.callout)
            }
            HStack {
                if connect.editing {
                    Button("Remove Server…", role: .destructive) {
                        if core.confirm("Remove \"\(connect.title)\"?", detail: "Its saved password goes too.", button: "Remove") {
                            core.update(.removeConnection(id: connect.id))
                        }
                    }
                }
                Spacer()
                if connect.busy { ProgressView().controlSize(.small) }
                Button("Cancel", role: .cancel) { core.update(.cancelConnect) }
                    .keyboardShortcut(.cancelAction)
                Button("Connect") {
                    core.update(.submitConnect(secret: Secret(text: secret), remember: remember))
                }
                .keyboardShortcut(.defaultAction)
                .disabled(connect.busy)
            }
        }
        .padding()
        .frame(width: 440)
    }

    private var secretLabel: String {
        current.scheme == .s3 ? "Secret key" : current.keyFile.isEmpty ? "Password" : "Key passphrase"
    }
}

/// A server's key, before it is trusted.
struct HostKeyQuestion: ViewModifier {
    let core: Core
    let window: UInt32

    func body(content: Content) -> some View {
        let key = core.view.hostKey
        content.confirmationDialog(
            "Is this \(key?.host ?? "the server")?",
            isPresented: Binding(
                get: { key != nil && core.view.firstWindow == window },
                set: { if !$0, core.view.hostKey != nil { core.update(.acceptHostKey(accept: false)) } }
            ),
            titleVisibility: .visible
        ) {
            Button("Trust This Key") { core.update(.acceptHostKey(accept: true)) }
            Button("Cancel", role: .cancel) { core.update(.acceptHostKey(accept: false)) }
        } message: {
            Text("The server showed this key, which wasn't accepted before:\n\(key?.fingerprint ?? "")\n"
                + "Only go on when it is the one the server's owner gave you.")
        }
    }
}

extension TabViewModel {
    /// The saved connection the tab shows a place of, from its path
    /// ("sftp://<id>/…").
    var connection: String? {
        guard location.kind == .remote, let range = path.range(of: "://") else { return nil }
        let rest = path[range.upperBound...]
        let id = rest.prefix { $0 != "/" }
        return id.isEmpty ? nil : String(id)
    }
}
