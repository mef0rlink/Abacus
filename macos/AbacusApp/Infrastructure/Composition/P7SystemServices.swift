import AbacusCore
import AppKit
import Carbon.HIToolbox
import Foundation
import os
import ServiceManagement
import UserNotifications

@MainActor
final class GlobalHotkey {
    private var hotKey: EventHotKeyRef?
    private var eventHandler: EventHandlerRef?
    var onPress: (@MainActor () -> Void)?

    func configure(_ choice: HotkeyChoice) -> String? {
        stop()
        var spec = EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed))
        let pointer = Unmanaged.passUnretained(self).toOpaque()
        let handlerStatus = InstallEventHandler(GetApplicationEventTarget(), { _, _, userData in
            guard let userData else { return noErr }
            let controller = Unmanaged<GlobalHotkey>.fromOpaque(userData).takeUnretainedValue()
            Task { @MainActor in controller.onPress?() }
            return noErr
        }, 1, &spec, pointer, &eventHandler)
        guard handlerStatus == noErr else { return "无法监听全局快捷键（\(handlerStatus)）" }
        let modifiers = UInt32(cmdKey | optionKey) | (choice == .controlOptionCommandK ? UInt32(controlKey) : 0)
        let identifier = EventHotKeyID(signature: 0x41626373, id: 1)
        let status = RegisterEventHotKey(UInt32(kVK_ANSI_K), modifiers, identifier,
                                        GetApplicationEventTarget(), 0, &hotKey)
        guard status == noErr else {
            stop()
            return choice == .optionCommandK
                ? "⌥⌘K 已被其他应用占用；可在设置中改用 ⌃⌥⌘K。"
                : "⌃⌥⌘K 已被其他应用占用；请关闭冲突的快捷键。"
        }
        return nil
    }

    func stop() {
        if let hotKey { UnregisterEventHotKey(hotKey); self.hotKey = nil }
        if let eventHandler { RemoveEventHandler(eventHandler); self.eventHandler = nil }
    }
}

@MainActor
enum LoginItemService {
    static var isRegistered: Bool {
        SMAppService.mainApp.status == .enabled || SMAppService.mainApp.status == .requiresApproval
    }
    static var notice: String? {
        SMAppService.mainApp.status == .requiresApproval ? "登录启动需要在系统设置的登录项中批准 Abacus。" : nil
    }
    static func setEnabled(_ enabled: Bool) throws {
        if enabled {
            if SMAppService.mainApp.status != .enabled { try SMAppService.mainApp.register() }
        } else if isRegistered {
            try SMAppService.mainApp.unregister()
        }
    }
}

final class ReminderNotificationDelegate: NSObject, UNUserNotificationCenterDelegate, @unchecked Sendable {
    @MainActor var onOpen: ((String?, String?) -> Void)?

    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter,
                                            didReceive response: UNNotificationResponse,
                                            withCompletionHandler completionHandler: @escaping () -> Void) {
        let data = response.notification.request.content.userInfo
        let ruleID = data["ruleID"] as? String
        let date = data["date"] as? String
        Task { @MainActor in self.onOpen?(ruleID, date) }
        completionHandler()
    }

    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter,
                                            willPresent notification: UNNotification,
                                            withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void) {
        completionHandler([.banner, .sound])
    }
}

@MainActor
final class ReminderScheduler {
    private let center = UNUserNotificationCenter.current()
    let delegate = ReminderNotificationDelegate()
    private var revision = 0

    init() { center.delegate = delegate }
    func invalidateRefresh() { revision += 1 }

    func refresh(_ requests: [LocalReminderRequest]) async throws {
        revision += 1
        let token = revision
        if !requests.isEmpty {
            let allowed = try await center.requestAuthorization(options: [.alert, .sound])
            guard token == revision else { throw CancellationError() }
            guard allowed else { throw ReminderError.authorizationDenied }
        }
        let pending = await center.pendingNotificationRequests()
        guard token == revision else { throw CancellationError() }
        center.removePendingNotificationRequests(withIdentifiers: pending.map(\.identifier).filter {
            $0.hasPrefix(LocalReminderPlanner.prefix)
        })
        for request in requests {
            guard token == revision else { throw CancellationError() }
            let content = UNMutableNotificationContent()
            content.title = request.kind == .recurring ? "Abacus 周期账目提醒" : "Abacus 记账提醒"
            content.body = request.kind == .recurring
                ? "有一项周期支出到期。打开 Abacus 完成记账。"
                : "到时间了，打开 Abacus 检查今天的账目。"
            content.sound = .default
            if let ruleID = request.ruleID { content.userInfo = ["ruleID": ruleID, "date": request.dueDate.iso8601] }
            var parts = LedgerTimeZone.calendar.dateComponents([.year, .month, .day, .hour, .minute, .second], from: request.fireAt)
            parts.timeZone = LedgerTimeZone.timeZone
            if request.repeats { parts.year = nil; parts.month = nil; parts.day = nil }
            let trigger = UNCalendarNotificationTrigger(dateMatching: parts, repeats: request.repeats)
            try await center.add(UNNotificationRequest(identifier: request.id, content: content, trigger: trigger))
        }
    }
}

enum ReminderError: LocalizedError {
    case authorizationDenied
    var errorDescription: String? { "通知权限未开启，请在系统设置中允许 Abacus 发送通知。" }
}
