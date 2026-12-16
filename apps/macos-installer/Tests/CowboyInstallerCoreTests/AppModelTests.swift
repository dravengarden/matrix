import CowboyInstallerCore
import Foundation
import Testing

@MainActor
struct AppModelTests {
    @Test
    func rejectsConcurrentInstall() async {
        let backend = MockInstallerBackend()
        backend.behavior = .wait
        let model = makeModel(backend: backend)

        #expect(model.startInstall(testRequest()))
        #expect(!model.startInstall(testRequest(token: "another-secret")))
        await Task.yield()
        #expect(backend.installCount == 1)

        backend.succeedWaitingInstall()
        await model.waitForCurrentInstall()
        #expect(model.installState.phase == .succeeded)
    }

    @Test
    func windowCloseDoesNotCancelBackgroundTask() async {
        let backend = MockInstallerBackend()
        backend.behavior = .wait
        let model = makeModel(backend: backend)
        let runtime = AppRuntime(model: model, launchAtLogin: LaunchAtLoginController(service: MockLoginItemService()))

        #expect(model.startInstall(testRequest()))
        await Task.yield()
        model.windowDidClose()

        #expect(runtime.model === model)
        #expect(model.isRunning)
        #expect(backend.installCount == 1)

        backend.succeedWaitingInstall()
        await model.waitForCurrentInstall()
    }

    @Test
    func recordsSuccessAndFailureTransitions() async {
        let success = MockInstallerBackend()
        let successModel = makeModel(backend: success)
        #expect(successModel.startInstall(testRequest()))
        await successModel.waitForCurrentInstall()
        #expect(successModel.installState.phase == .succeeded)
        #expect(successModel.history.first?.result == .succeeded)

        let failure = MockInstallerBackend()
        failure.behavior = .fail(TestFailure(errorDescription: "network unavailable"))
        let failureModel = makeModel(backend: failure)
        #expect(failureModel.startInstall(testRequest()))
        await failureModel.waitForCurrentInstall()
        #expect(failureModel.installState.phase == .failed)
        #expect(failureModel.installState.errorMessage == "network unavailable")
        #expect(failureModel.history.first?.result == .failed)
    }

    @Test
    func recordsCancellation() async {
        let backend = MockInstallerBackend()
        backend.behavior = .wait
        let model = makeModel(backend: backend)
        #expect(model.startInstall(testRequest()))
        await Task.yield()

        model.cancelInstall()
        await model.waitForCurrentInstall()

        #expect(model.installState.phase == .cancelled)
        #expect(model.history.first?.result == .cancelled)
    }

    @Test
    func recoversPendingTaskAsInterrupted() {
        let persistence = MemoryPersistence()
        persistence.pending = PendingInstall(startedAt: .now.addingTimeInterval(-60), targetVersion: "1.2.3")
        let model = makeModel(backend: MockInstallerBackend(), persistence: persistence)

        #expect(model.installState.phase == .interrupted)
        #expect(model.history.first?.result == .interrupted)
        #expect(persistence.pending == nil)
    }

    @Test
    func menuAndWindowShareOneStateSource() {
        let model = makeModel(backend: MockInstallerBackend())
        let runtime = AppRuntime(model: model, launchAtLogin: LaunchAtLoginController(service: MockLoginItemService()))

        #expect(runtime.menuModel === runtime.windowModel)
    }

    @Test
    func startsAndStopsTheDetectedLaunchAgent() async {
        let detector = StubStatusDetector()
        detector.status = installedStatus(running: false)
        let service = MockMachineServiceController()
        service.onStart = { detector.status = installedStatus(running: true) }
        service.onStop = { detector.status = installedStatus(running: false) }
        let model = makeModel(
            backend: MockInstallerBackend(),
            detector: detector,
            machineService: service
        )

        #expect(model.startMachine())
        await model.waitForServiceAction()
        #expect(model.isMachineRunning)
        #expect(service.startCount == 1)

        #expect(model.stopMachine())
        await model.waitForServiceAction()
        #expect(!model.isMachineRunning)
        #expect(service.stopCount == 1)
    }

    @Test
    func failedDependencyCheckDoesNotOverrideRunningMachineMenuBarStatus() async {
        let persistence = MemoryPersistence()
        persistence.settings.controllerURL = "https://matrix.example"
        let detector = StubStatusDetector()
        detector.status = installedStatus(running: true)
        let client = MockMatrixServiceClient()
        let model = makeModel(
            backend: MockInstallerBackend(),
            persistence: persistence,
            detector: detector,
            serviceClient: client
        )

        #expect(model.signIn(account: "owner", password: "password"))
        await model.waitForAccountAction()
        client.error = TestFailure(errorDescription: "dependency service unavailable")

        #expect(model.checkDependencies())
        await model.waitForDependencyAction()

        #expect(model.dependencyUpdateState.phase == .failed)
        #expect(model.menuBarStatus == MenuBarStatus(
            symbolName: "bolt.horizontal.circle.fill",
            message: "Matrix Machine is running",
            tone: .healthy
        ))
    }

    @Test
    func serverRuntimeHealthOverridesLocalLaunchAgentPresence() async {
        let persistence = MemoryPersistence()
        persistence.settings.controllerURL = "https://matrix.example"
        let detector = StubStatusDetector()
        detector.status = installedStatus(running: true)
        let client = MockMatrixServiceClient()
        client.machineSummary = ManagedMachineSummary(
            id: "macbook-air",
            displayName: "MacBook Air",
            status: "online",
            connected: false,
            health: ManagedMachineHealth(
                state: "degraded",
                reason: "runtime_unavailable",
                observedAtMilliseconds: 200,
                lastSeenAtMilliseconds: 150
            ),
            activeSessions: 0,
            pendingUpdates: [],
            components: []
        )
        let model = makeModel(
            backend: MockInstallerBackend(),
            persistence: persistence,
            detector: detector,
            serviceClient: client
        )

        await model.refreshAllAndWait()

        #expect(model.isMachineRunning)
        #expect(model.menuBarStatus == MenuBarStatus(
            symbolName: "exclamationmark.triangle.fill",
            message: "Matrix Machine is not responding",
            tone: .attention
        ))
    }

    @Test
    func serverReadyHealthOverridesMissingLocalLaunchAgentProcess() async {
        let persistence = MemoryPersistence()
        persistence.settings.controllerURL = "https://matrix.example"
        let detector = StubStatusDetector()
        detector.status = installedStatus(running: false)
        let client = MockMatrixServiceClient()
        let model = makeModel(
            backend: MockInstallerBackend(),
            persistence: persistence,
            detector: detector,
            serviceClient: client
        )

        await model.refreshAllAndWait()

        #expect(!model.isMachineRunning)
        #expect(model.menuBarStatus == MenuBarStatus(
            symbolName: "bolt.horizontal.circle.fill",
            message: "Matrix Machine is running",
            tone: .healthy
        ))
    }

    @Test
    func controllerOutageDoesNotGuessMachineHealthFromLocalProcess() async {
        let persistence = MemoryPersistence()
        persistence.settings.controllerURL = "https://matrix.example"
        let detector = StubStatusDetector()
        detector.status = installedStatus(running: true)
        let client = MockMatrixServiceClient()
        client.error = TestFailure(errorDescription: "service unavailable")
        let model = makeModel(
            backend: MockInstallerBackend(),
            persistence: persistence,
            detector: detector,
            serviceClient: client
        )

        await model.refreshAllAndWait()

        #expect(model.remoteMachine == nil)
        #expect(model.menuBarStatus == MenuBarStatus(
            symbolName: "questionmark.circle",
            message: "Matrix Machine status is unavailable",
            tone: .attention
        ))
    }

    @Test
    func signsInThenAppliesDependencyPlan() async {
        let persistence = MemoryPersistence()
        persistence.settings.controllerURL = "https://matrix.example"
        let detector = StubStatusDetector()
        detector.status = installedStatus(running: true)
        let client = MockMatrixServiceClient()
        let update = DependencyUpdateItem(
            component: .init(kind: "provider_cli", slot: "codex"),
            displayName: "Codex CLI",
            currentVersion: "1.0.0",
            targetVersion: "1.1.0",
            activeLeases: 0,
            channel: .npm
        )
        client.plan = DependencyUpdatePlan(
            machineID: "macbook-air",
            machineName: "MacBook Air",
            activeSessions: 0,
            items: [update]
        )
        let model = makeModel(
            backend: MockInstallerBackend(),
            persistence: persistence,
            detector: detector,
            serviceClient: client
        )

        #expect(model.signIn(account: "owner", password: "password"))
        await model.waitForAccountAction()
        #expect(model.accountStatus.canManageDependencies)

        #expect(model.checkDependencies())
        await model.waitForDependencyAction()
        #expect(model.dependencyUpdateState.plan?.items == [update])

        #expect(model.applyDependencyUpdates())
        await model.waitForDependencyAction()
        #expect(client.applied == [update])
        #expect(model.dependencyUpdateState.phase == .succeeded)
    }

    @Test
    func successfulSignInStoresOneServiceScopedAutomaticCredential() async {
        let persistence = MemoryPersistence()
        persistence.settings.controllerURL = "https://matrix.example"
        let client = MockMatrixServiceClient()
        let credentialStore = MemoryServiceCredentialStore()
        let model = makeModel(
            backend: MockInstallerBackend(),
            persistence: persistence,
            serviceClient: client,
            credentialStore: credentialStore
        )

        #expect(model.signIn(account: "owner", password: "password", remember: true))
        await model.waitForAccountAction()

        #expect(credentialStore.credentials["https://matrix.example"] == .init(
            account: "owner",
            password: "password"
        ))
        #expect(model.savedLoginAvailable)
    }

    @Test
    func cardeaCallbackCompletesOneFederatedSignInWithoutSavingAPassword() async {
        let persistence = MemoryPersistence()
        persistence.settings.controllerURL = "https://matrix.example"
        let client = MockMatrixServiceClient()
        client.signInStatus = AccountStatus(
            phase: .signedIn,
            account: "owner",
            role: "owner",
            administratorAccess: true,
            message: "all account planes ready"
        )
        let credentialStore = MemoryServiceCredentialStore()
        let model = makeModel(
            backend: MockInstallerBackend(),
            persistence: persistence,
            serviceClient: client,
            credentialStore: credentialStore
        )
        let provider = AccountSignInProvider(
            id: "cardea",
            displayName: "Cardea",
            startPath: "/api/auth/providers/cardea/start"
        )

        #expect(model.beginFederatedSignIn(provider: provider) != nil)
        #expect(model.completeFederatedSignIn(
            callbackURL: URL(string: "xyz.stormbird.matrix.manager://auth/callback?code=\(String(repeating: "a", count: 64))")!
        ))
        await model.waitForAccountAction()

        #expect(client.oidcStartCount == 1)
        #expect(client.oidcCompleteCount == 1)
        #expect(model.accountStatus.canManageDependencies)
        #expect(credentialStore.credentials.isEmpty)
    }

    @Test
    func passkeyRefreshSettingIsOptInAndServerBacked() async {
        let persistence = MemoryPersistence()
        persistence.settings.controllerURL = "https://matrix.example"
        let client = MockMatrixServiceClient()
        client.status = AccountStatus(
            phase: .signedIn,
            account: "owner",
            role: "owner",
            administratorAccess: true,
            passkeySessionRefresh: PasskeySessionRefreshStatus(
                registeredCount: 1,
                enabled: false,
                intervalMilliseconds: 604_800_000
            ),
            message: "signed in"
        )
        client.signInStatus = AccountStatus(
            phase: .signedIn,
            account: "owner",
            role: "owner",
            administratorAccess: true,
            passkeySessionRefresh: PasskeySessionRefreshStatus(
                registeredCount: 1,
                enabled: true,
                intervalMilliseconds: 86_400_000
            ),
            message: "updated"
        )
        let model = makeModel(
            backend: MockInstallerBackend(),
            persistence: persistence,
            serviceClient: client
        )

        await model.refreshAllAndWait()
        #expect(model.setPasskeySessionRefresh(
            enabled: true,
            intervalMilliseconds: 86_400_000
        ))
        await model.waitForAccountAction()

        #expect(client.passkeyRefreshCount == 1)
        #expect(model.accountStatus.passkeySessionRefresh?.enabled == true)
        #expect(model.accountStatus.passkeySessionRefresh?.intervalMilliseconds == 86_400_000)
    }

    @Test
    func automaticSignInRestoresAdministratorWithoutLosingLocalOwner() async {
        let persistence = MemoryPersistence()
        persistence.settings.controllerURL = "https://matrix.example"
        let client = MockMatrixServiceClient()
        client.status = AccountStatus(
            phase: .localOwner,
            account: "local",
            role: "owner",
            administratorAccess: false,
            message: "local access"
        )
        client.signInStatus = AccountStatus(
            phase: .signedIn,
            account: "owner",
            role: "owner",
            administratorAccess: true,
            message: "all accounts ready"
        )
        let credentialStore = MemoryServiceCredentialStore()
        credentialStore.credentials["https://matrix.example"] = .init(
            account: "owner",
            password: "password"
        )
        let model = makeModel(
            backend: MockInstallerBackend(),
            persistence: persistence,
            serviceClient: client,
            credentialStore: credentialStore
        )

        await model.refreshAllAndWait()
        await model.waitForAccountAction()

        #expect(client.signInCount == 1)
        #expect(model.accountStatus.phase == .signedIn)
        #expect(model.accountStatus.canManageDependencies)
        #expect(model.savedLoginAvailable)
    }

    @Test
    func rejectedAdministratorSignInPreservesLocalProductAccess() async {
        let persistence = MemoryPersistence()
        persistence.settings.controllerURL = "https://matrix.example"
        let client = MockMatrixServiceClient()
        client.status = AccountStatus(
            phase: .localOwner,
            account: "local",
            role: "owner",
            administratorAccess: false,
            message: "local access"
        )
        let model = makeModel(
            backend: MockInstallerBackend(),
            persistence: persistence,
            serviceClient: client
        )

        await model.refreshAllAndWait()
        client.error = MatrixServiceClientError.requestFailed(401, "invalid credentials")

        #expect(model.signIn(account: "owner", password: "wrong", remember: true))
        await model.waitForAccountAction()

        #expect(model.accountStatus.phase == .localOwner)
        #expect(model.accountStatus.canReadProduct)
        #expect(!model.accountStatus.canManageDependencies)
        #expect(model.accountStatus.errorMessage == "invalid credentials")
    }

    @Test
    func signOutForgetsAutomaticCredentialBeforeCallingService() async {
        let persistence = MemoryPersistence()
        persistence.settings.controllerURL = "https://matrix.example"
        let credentialStore = MemoryServiceCredentialStore()
        credentialStore.credentials["https://matrix.example"] = .init(
            account: "owner",
            password: "password"
        )
        let model = makeModel(
            backend: MockInstallerBackend(),
            persistence: persistence,
            credentialStore: credentialStore
        )

        #expect(model.signOut())
        await model.waitForAccountAction()

        #expect(credentialStore.credentials["https://matrix.example"] == nil)
        #expect(!model.savedLoginAvailable)
    }
}

private func installedStatus(running: Bool) -> InstalledStatus {
    InstalledStatus(
        isInstalled: true,
        version: "1.2.3",
        location: "/state",
        serviceOrigin: "https://matrix.example",
        machineID: "macbook-air",
        launchAgentLabel: "xyz.stormbird.matrix-machine",
        launchAgentPath: "/Users/test/Library/LaunchAgents/xyz.stormbird.matrix-machine.plist",
        launchAgentLoaded: running
    )
}
