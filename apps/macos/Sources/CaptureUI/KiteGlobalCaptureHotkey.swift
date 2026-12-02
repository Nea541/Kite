import Carbon
import Foundation

@MainActor
final class KiteGlobalCaptureHotkey {
    static let shared = KiteGlobalCaptureHotkey()

    private var hotKeyRef: EventHotKeyRef?
    private var handlerRef: EventHandlerRef?
    private var action: (() -> Void)?
    private(set) var registrationStatus: OSStatus?

    var isRegistered: Bool { hotKeyRef != nil }

    func register(action: @escaping () -> Void) {
        unregister()
        self.action = action
        // This is the CaptureUI startup hook available without moving pin
        // lifecycle state into KiteMacApp. Core remains the only persistence
        // owner; this only reconstructs native windows from pin.inspect.
        KiteCaptureCoordinator.shared.restorePinnedWindowsIfNeeded(core: KiteCore())

        var eventType = EventTypeSpec(
            eventClass: OSType(kEventClassKeyboard),
            eventKind: UInt32(kEventHotKeyPressed)
        )
        let installStatus = InstallEventHandler(
            GetApplicationEventTarget(),
            kiteGlobalHotKeyHandler,
            1,
            &eventType,
            UnsafeMutableRawPointer(Unmanaged.passUnretained(self).toOpaque()),
            &handlerRef
        )
        guard installStatus == noErr else {
            registrationStatus = installStatus
            return
        }

        let hotKeyID = EventHotKeyID(signature: kiteHotKeySignature, id: 1)
        let modifiers = UInt32(controlKey | cmdKey | shiftKey)
        let registerStatus = RegisterEventHotKey(
            UInt32(kVK_ANSI_4),
            modifiers,
            hotKeyID,
            GetApplicationEventTarget(),
            0,
            &hotKeyRef
        )
        registrationStatus = registerStatus
        if registerStatus != noErr {
            hotKeyRef = nil
            if let handlerRef {
                RemoveEventHandler(handlerRef)
                self.handlerRef = nil
            }
        }
    }

    func unregister() {
        if let hotKeyRef {
            UnregisterEventHotKey(hotKeyRef)
            self.hotKeyRef = nil
        }
        if let handlerRef {
            RemoveEventHandler(handlerRef)
            self.handlerRef = nil
        }
        action = nil
        registrationStatus = nil
    }

    fileprivate func perform() {
        action?()
    }

}

private let kiteHotKeySignature: OSType = {
    "KITE".utf8.reduce(0) { ($0 << 8) | OSType($1) }
}()

private let kiteGlobalHotKeyHandler: EventHandlerUPP = { _, event, userData in
    guard let event, let userData else { return OSStatus(eventNotHandledErr) }
    var hotKeyID = EventHotKeyID()
    let status = GetEventParameter(
        event,
        EventParamName(kEventParamDirectObject),
        EventParamType(typeEventHotKeyID),
        nil,
        MemoryLayout<EventHotKeyID>.size,
        nil,
        &hotKeyID
    )
    guard status == noErr, hotKeyID.signature == kiteHotKeySignature else {
        return OSStatus(eventNotHandledErr)
    }
    let hotkey = Unmanaged<KiteGlobalCaptureHotkey>
        .fromOpaque(userData)
        .takeUnretainedValue()
    Task { @MainActor in
        hotkey.perform()
    }
    return noErr
}

