import Foundation
import UserNotifications

/// Notifications for commands that wait for the user, with Approve and Deny on the
/// notification itself, so a request can be answered without opening the window.
final class ApprovalNotifications: NSObject, UNUserNotificationCenterDelegate {
    private static let category = "run-request"
    private static let approve = "approve"
    private static let deny = "deny"

    /// Called on the main queue.
    var onApprove: ((String) -> Void)?
    var onDeny: ((String) -> Void)?
    var onOpen: (() -> Void)?

    private var center: UNUserNotificationCenter { .current() }

    func start() {
        center.delegate = self
        let actions = [
            UNNotificationAction(identifier: Self.approve, title: "Approve"),
            UNNotificationAction(identifier: Self.deny, title: "Deny", options: [.destructive]),
        ]
        center.setNotificationCategories([UNNotificationCategory(identifier: Self.category, actions: actions, intentIdentifiers: [])])
    }

    /// Asked when a watch is paired, not at launch: before that there is nothing to notify about.
    func askPermission() {
        center.requestAuthorization(options: [.alert, .sound]) { _, _ in }
    }

    func post(_ record: CommandRecord) {
        let content = UNMutableNotificationContent()
        content.title = record.write ? "LensFace wants to run a command" : "LensFace wants to read on this Mac"
        content.subtitle = record.reason
        content.body = record.command
        content.sound = .default
        content.categoryIdentifier = Self.category
        center.add(UNNotificationRequest(identifier: record.id, content: content, trigger: nil))
    }

    /// Takes back the notifications of requests that were answered some other way.
    func withdraw(_ ids: [String]) {
        guard !ids.isEmpty else { return }
        center.removeDeliveredNotifications(withIdentifiers: ids)
    }

    func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification,
                                withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void) {
        completionHandler([.banner, .sound])
    }

    func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
                                withCompletionHandler completionHandler: @escaping () -> Void) {
        let id = response.notification.request.identifier
        let action = response.actionIdentifier
        DispatchQueue.main.async { [self] in
            switch action {
            case Self.approve: onApprove?(id)
            case Self.deny: onDeny?(id)
            case UNNotificationDismissActionIdentifier: break
            default: onOpen?()
            }
            completionHandler()
        }
    }
}
