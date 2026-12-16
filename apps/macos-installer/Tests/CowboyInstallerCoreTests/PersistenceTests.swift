import CowboyInstallerCore
import Foundation
import Testing

struct PersistenceTests {
    @Test
    func settingsPersistAcrossStoreInstances() {
        let suite = "MatrixInstallerTests.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        let first = UserDefaultsInstallerPersistence(defaults: defaults)
        let expected = InstallerSettings(
            controllerURL: "https://matrix.stormbird.xyz",
            workspaceDirectory: "/Users/test/work",
            stateDirectory: "/Users/test/state",
            automaticallyCheckForUpdates: false,
            notificationsEnabled: false
        )

        first.saveSettings(expected)
        let second = UserDefaultsInstallerPersistence(defaults: defaults)

        #expect(second.loadSettings() == expected)
    }

    @Test
    func migratesLegacyCowboyManagerStateOnceWithoutOverwritingExistingMatrixSettings() {
        let legacySuite = "LegacyCowboyManagerTests.\(UUID().uuidString)"
        let matrixSuite = "MatrixManagerTests.\(UUID().uuidString)"
        let legacyDefaults = UserDefaults(suiteName: legacySuite)!
        let matrixDefaults = UserDefaults(suiteName: matrixSuite)!
        defer {
            legacyDefaults.removePersistentDomain(forName: legacySuite)
            matrixDefaults.removePersistentDomain(forName: matrixSuite)
        }

        let legacyStore = UserDefaultsInstallerPersistence(defaults: legacyDefaults)
        let legacySettings = InstallerSettings(
            controllerURL: "https://cowboy.stormbird.xyz",
            workspaceDirectory: "/Users/test/legacy-work",
            stateDirectory: "/Users/test/custom-cowboy-state",
            automaticallyCheckForUpdates: false,
            notificationsEnabled: true
        )
        let legacyRecord = ActivityRecord(
            startedAt: Date(timeIntervalSince1970: 1_700_000_000),
            endedAt: Date(timeIntervalSince1970: 1_700_000_030),
            targetVersion: "0.1.5",
            result: .succeeded,
            summary: "Installed",
            details: "ok"
        )
        let legacyPending = PendingInstall(
            startedAt: Date(timeIntervalSince1970: 1_700_000_100),
            targetVersion: "0.1.6"
        )
        legacyStore.saveSettings(legacySettings)
        legacyStore.saveHistory([legacyRecord])
        legacyStore.savePendingInstall(legacyPending)

        let migrated = UserDefaultsInstallerPersistence(
            defaults: matrixDefaults,
            legacyDefaults: legacyDefaults
        )
        #expect(migrated.loadSettings() == legacySettings)
        #expect(migrated.loadHistory() == [legacyRecord])
        #expect(migrated.loadPendingInstall() == legacyPending)

        let updatedMatrixSettings = InstallerSettings(
            controllerURL: "https://matrix.stormbird.xyz",
            workspaceDirectory: "/Users/test/matrix-work",
            stateDirectory: "/Users/test/matrix-state",
            automaticallyCheckForUpdates: true,
            notificationsEnabled: false
        )
        migrated.saveSettings(updatedMatrixSettings)
        migrated.savePendingInstall(nil)

        // Mutate the legacy domain after migration; re-opening must not re-import or overwrite.
        legacyStore.saveSettings(InstallerSettings(
            controllerURL: "https://stale-legacy.example",
            workspaceDirectory: "/Users/test/stale",
            stateDirectory: "/Users/test/stale-state"
        ))

        let reopened = UserDefaultsInstallerPersistence(
            defaults: matrixDefaults,
            legacyDefaults: legacyDefaults
        )
        #expect(reopened.loadSettings() == updatedMatrixSettings)
        #expect(reopened.loadHistory() == [legacyRecord])
        #expect(reopened.loadPendingInstall() == nil)
    }

    @Test
    func doesNotOverwriteAlreadyPopulatedMatrixSettingsDuringFirstMigration() {
        let legacySuite = "LegacyCowboyManagerExistingTests.\(UUID().uuidString)"
        let matrixSuite = "MatrixManagerExistingTests.\(UUID().uuidString)"
        let legacyDefaults = UserDefaults(suiteName: legacySuite)!
        let matrixDefaults = UserDefaults(suiteName: matrixSuite)!
        defer {
            legacyDefaults.removePersistentDomain(forName: legacySuite)
            matrixDefaults.removePersistentDomain(forName: matrixSuite)
        }

        let legacyStore = UserDefaultsInstallerPersistence(defaults: legacyDefaults)
        legacyStore.saveSettings(InstallerSettings(
            controllerURL: "https://cowboy.stormbird.xyz",
            workspaceDirectory: "/Users/test/legacy-work",
            stateDirectory: "/Users/test/legacy-state"
        ))

        let existingMatrixSettings = InstallerSettings(
            controllerURL: "https://matrix.stormbird.xyz",
            workspaceDirectory: "/Users/test/matrix-work",
            stateDirectory: "/Users/test/matrix-state"
        )
        UserDefaultsInstallerPersistence(defaults: matrixDefaults).saveSettings(existingMatrixSettings)

        let reopened = UserDefaultsInstallerPersistence(
            defaults: matrixDefaults,
            legacyDefaults: legacyDefaults
        )
        #expect(reopened.loadSettings() == existingMatrixSettings)
    }
}
