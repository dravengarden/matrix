#import <AuthenticationServices/AuthenticationServices.h>
#import <UIKit/UIKit.h>
#import <WebKit/WebKit.h>
#import <objc/runtime.h>

// This bridge is deliberately ceremony-only. JavaScript obtains the challenge
// from Matrix and submits the standard WebAuthn JSON result back to Matrix;
// native code never receives a cookie, password, account role, or plugin state.

typedef void (^MatrixPasskeyReply)(id _Nullable, NSString *_Nullable);

static NSString *matrixBase64Url(NSData *data) {
    NSString *encoded = [data base64EncodedStringWithOptions:0];
    encoded = [encoded stringByReplacingOccurrencesOfString:@"+" withString:@"-"];
    encoded = [encoded stringByReplacingOccurrencesOfString:@"/" withString:@"_"];
    return [encoded stringByTrimmingCharactersInSet:
        [NSCharacterSet characterSetWithCharactersInString:@"="]];
}

static NSData *matrixDecodeBase64Url(id value) {
    if (![value isKindOfClass:NSString.class]) return nil;
    NSString *encoded = [(NSString *)value
        stringByReplacingOccurrencesOfString:@"-" withString:@"+"];
    encoded = [encoded stringByReplacingOccurrencesOfString:@"_" withString:@"/"];
    NSUInteger remainder = encoded.length % 4;
    if (remainder != 0) {
        encoded = [encoded stringByPaddingToLength:encoded.length + (4 - remainder)
                                        withString:@"="
                                   startingAtIndex:0];
    }
    return [[NSData alloc] initWithBase64EncodedString:encoded options:0];
}

static NSDictionary *matrixFailure(NSString *code, NSString *message) {
    return @{
        @"ok": @NO,
        @"error": @{
            @"code": code ?: @"native_failure",
            @"message": message ?: @"Native Passkey verification failed.",
        },
    };
}

static BOOL matrixConfiguredForRelyingParty(NSString *rpID) {
    if (rpID.length == 0) return NO;
    id configured = [NSBundle.mainBundle
        objectForInfoDictionaryKey:@"MatrixNativePasskeyRelyingPartyIdentifiers"];
    if (![configured isKindOfClass:NSArray.class]) {
        configured = [NSBundle.mainBundle
            objectForInfoDictionaryKey:@"CowboyNativePasskeyRelyingPartyIdentifiers"];
    }
    if (![configured isKindOfClass:NSArray.class]) return NO;
    for (id candidate in (NSArray *)configured) {
        if ([candidate isKindOfClass:NSString.class] &&
            [(NSString *)candidate isEqualToString:rpID]) return YES;
    }
    return NO;
}

static BOOL matrixMessageMatchesRelyingParty(
    WKScriptMessage *message,
    NSString *rpID
) {
    WKSecurityOrigin *origin = message.frameInfo.securityOrigin;
    return message.frameInfo.isMainFrame &&
        [origin.protocol isEqualToString:@"https"] &&
        [origin.host isEqualToString:rpID];
}

static ASAuthorizationPublicKeyCredentialUserVerificationPreference
matrixUserVerification(id value) API_AVAILABLE(ios(15.0)) {
    if ([value isEqual:@"discouraged"]) {
        return ASAuthorizationPublicKeyCredentialUserVerificationPreferenceDiscouraged;
    }
    if ([value isEqual:@"preferred"]) {
        return ASAuthorizationPublicKeyCredentialUserVerificationPreferencePreferred;
    }
    // Matrix sessions require a fresh local user-verification signal. An
    // omitted or unknown preference therefore fails to the strongest mode.
    return ASAuthorizationPublicKeyCredentialUserVerificationPreferenceRequired;
}

static NSArray<ASAuthorizationPlatformPublicKeyCredentialDescriptor *> *
matrixCredentialDescriptors(id value) API_AVAILABLE(ios(15.0)) {
    if (![value isKindOfClass:NSArray.class]) return @[];
    NSMutableArray *descriptors = [NSMutableArray array];
    for (id candidate in (NSArray *)value) {
        if (![candidate isKindOfClass:NSDictionary.class]) continue;
        NSData *credentialID = matrixDecodeBase64Url(candidate[@"id"]);
        if (credentialID.length == 0) continue;
        [descriptors addObject:[[ASAuthorizationPlatformPublicKeyCredentialDescriptor alloc]
            initWithCredentialID:credentialID]];
    }
    return descriptors;
}

static UIWindow *matrixPasskeyWindow(void) {
    for (UIScene *scene in UIApplication.sharedApplication.connectedScenes) {
        if (![scene isKindOfClass:UIWindowScene.class] ||
            scene.activationState != UISceneActivationStateForegroundActive) continue;
        for (UIWindow *window in ((UIWindowScene *)scene).windows) {
            if (window.isKeyWindow) return window;
        }
    }
    return UIApplication.sharedApplication.windows.firstObject;
}

@class MatrixPasskeyHandler;

@interface MatrixPasskeyCoordinator : NSObject
    <ASAuthorizationControllerDelegate,
     ASAuthorizationControllerPresentationContextProviding>
@property(nonatomic, copy) NSString *action;
@property(nonatomic, copy) MatrixPasskeyReply reply;
@property(nonatomic, strong) ASAuthorizationController *controller;
@property(nonatomic, weak) MatrixPasskeyHandler *owner;
@end

@interface MatrixPasskeyHandler : NSObject <WKScriptMessageHandlerWithReply>
@property(nonatomic, strong) MatrixPasskeyCoordinator *active;
- (void)finishCoordinator:(MatrixPasskeyCoordinator *)coordinator
                    reply:(NSDictionary *)reply;
@end

// When the iOS build does not carry an active Associated Domains entitlement
// (for example on a private tailnet origin unreachable by Apple's AASA CDN),
// direct AuthenticationServices Passkeys report as unavailable. The secure
// fallback still needs a native lifecycle owner:
// ASWebAuthenticationSession observes a fixed callback from Matrix's external
// WebAuthn page and closes itself on success or cancellation, even while the
// initiating WKWebView is suspended underneath it.
@class MatrixPasskeyBrowserHandler;

@interface MatrixPasskeyBrowserCoordinator : NSObject
    <ASWebAuthenticationPresentationContextProviding>
@property(nonatomic, copy) MatrixPasskeyReply reply;
@property(nonatomic, strong) ASWebAuthenticationSession *session;
@property(nonatomic, weak) MatrixPasskeyBrowserHandler *owner;
@end

@interface MatrixPasskeyBrowserHandler : NSObject <WKScriptMessageHandlerWithReply>
@property(nonatomic, strong) MatrixPasskeyBrowserCoordinator *active;
- (void)finishCoordinator:(MatrixPasskeyBrowserCoordinator *)coordinator
               callbackURL:(NSURL *_Nullable)callbackURL
                     error:(NSError *_Nullable)error;
@end

static NSInteger matrixDefaultPort(NSString *scheme) {
    if ([scheme caseInsensitiveCompare:@"https"] == NSOrderedSame) return 443;
    if ([scheme caseInsensitiveCompare:@"http"] == NSOrderedSame) return 80;
    return 0;
}

static BOOL matrixExternalPasskeyURLAllowed(
    WKScriptMessage *message,
    NSURL *url
) {
    if (url == nil || !message.frameInfo.isMainFrame) return NO;
    WKSecurityOrigin *origin = message.frameInfo.securityOrigin;
    NSString *scheme = url.scheme.lowercaseString;
    NSString *originScheme = origin.protocol.lowercaseString;
    if (!([scheme isEqualToString:@"https"] || [scheme isEqualToString:@"http"]) ||
        ![scheme isEqualToString:originScheme] ||
        url.host.length == 0 || origin.host.length == 0 ||
        [url.host caseInsensitiveCompare:origin.host] != NSOrderedSame ||
        ![url.path isEqualToString:@"/passkey.html"] ||
        url.query.length != 0) return NO;

    NSInteger originPort = origin.port > 0
        ? origin.port
        : matrixDefaultPort(originScheme);
    NSInteger urlPort = url.port != nil
        ? url.port.integerValue
        : matrixDefaultPort(scheme);
    if (originPort != urlPort) return NO;

    NSURLComponents *fragment = [[NSURLComponents alloc] init];
    fragment.query = url.fragment;
    NSString *transaction = nil;
    NSString *callback = nil;
    NSArray<NSURLQueryItem *> *items = fragment.queryItems ?: @[];
    if (items.count != 2) return NO;
    for (NSURLQueryItem *item in items) {
        if ([item.name isEqualToString:@"transaction"]) transaction = item.value;
        if ([item.name isEqualToString:@"callback"]) callback = item.value;
    }
    if (transaction.length != 64 || ![callback isEqualToString:@"native"]) return NO;
    NSCharacterSet *nonHex =
        [[NSCharacterSet characterSetWithCharactersInString:@"0123456789abcdef"] invertedSet];
    return [transaction rangeOfCharacterFromSet:nonHex].location == NSNotFound;
}

static NSString *matrixPasskeyBrowserCallbackStatus(NSURL *url) {
    if (url == nil ||
        ![url.scheme.lowercaseString isEqualToString:@"cowboy-passkey"] ||
        ![url.host.lowercaseString isEqualToString:@"complete"]) return nil;
    NSURLComponents *components = [NSURLComponents componentsWithURL:url
                                             resolvingAgainstBaseURL:NO];
    for (NSURLQueryItem *item in components.queryItems ?: @[]) {
        if (![item.name isEqualToString:@"status"]) continue;
        if ([item.value isEqualToString:@"complete"] ||
            [item.value isEqualToString:@"cancelled"] ||
            [item.value isEqualToString:@"failed"]) return item.value;
    }
    return nil;
}

@implementation MatrixPasskeyBrowserCoordinator

- (ASPresentationAnchor)presentationAnchorForWebAuthenticationSession:
    (__unused ASWebAuthenticationSession *)session {
    return matrixPasskeyWindow();
}

@end


@implementation MatrixPasskeyBrowserHandler

- (void)finishCoordinator:(MatrixPasskeyBrowserCoordinator *)coordinator
               callbackURL:(NSURL *)callbackURL
                     error:(NSError *)error {
    if (coordinator == nil || coordinator != self.active) return;
    MatrixPasskeyReply reply = coordinator.reply;
    coordinator.reply = nil;
    coordinator.session = nil;
    self.active = nil;
    if (reply == nil) return;

    if ([error.domain isEqualToString:ASWebAuthenticationSessionErrorDomain] &&
        error.code == ASWebAuthenticationSessionErrorCodeCanceledLogin) {
        reply(@{ @"ok": @YES, @"status": @"cancelled" }, nil);
        return;
    }
    if (error != nil) {
        reply(matrixFailure(
            @"browser_failure",
            @"The system Passkey browser could not complete the request."
        ), nil);
        return;
    }
    NSString *status = matrixPasskeyBrowserCallbackStatus(callbackURL);
    if (status == nil) {
        reply(matrixFailure(
            @"invalid_callback",
            @"The system Passkey browser returned an invalid callback."
        ), nil);
        return;
    }
    reply(@{ @"ok": @YES, @"status": status }, nil);
}

- (void)userContentController:(__unused WKUserContentController *)userContentController
      didReceiveScriptMessage:(WKScriptMessage *)message
                  replyHandler:(MatrixPasskeyReply)replyHandler {
    // Handlers are reachable from every frame of the page, including the
    // sandboxed subframes (req-n9s002, req-934h0v): only the
    // main frame may drive the Passkey browser, including `close`.
    if (!message.frameInfo.isMainFrame ||
        ![message.body isKindOfClass:NSDictionary.class]) {
        replyHandler(matrixFailure(
            @"invalid_request",
            @"Invalid native Passkey browser request."
        ), nil);
        return;
    }
    NSDictionary *body = message.body;
    NSString *action = [body[@"action"] isKindOfClass:NSString.class]
        ? body[@"action"] : @"";
    if ([action isEqualToString:@"close"]) {
        [self.active.session cancel];
        replyHandler(@{ @"ok": @YES }, nil);
        return;
    }
    NSString *rawURL = [body[@"url"] isKindOfClass:NSString.class]
        ? body[@"url"] : @"";
    NSURL *url = rawURL.length > 0 ? [NSURL URLWithString:rawURL] : nil;
    if (![action isEqualToString:@"open"] ||
        !matrixExternalPasskeyURLAllowed(message, url)) {
        replyHandler(matrixFailure(
            @"invalid_request",
            @"Matrix rejected an invalid Passkey browser URL."
        ), nil);
        return;
    }
    if (self.active != nil) {
        replyHandler(matrixFailure(
            @"busy",
            @"Another Passkey browser request is already active."
        ), nil);
        return;
    }

    MatrixPasskeyBrowserCoordinator *coordinator =
        [[MatrixPasskeyBrowserCoordinator alloc] init];
    coordinator.reply = replyHandler;
    coordinator.owner = self;
    __weak MatrixPasskeyBrowserHandler *weakSelf = self;
    coordinator.session = [[ASWebAuthenticationSession alloc]
        initWithURL:url
        callbackURLScheme:@"cowboy-passkey"
        completionHandler:^(NSURL *callbackURL, NSError *error) {
            dispatch_async(dispatch_get_main_queue(), ^{
                [weakSelf finishCoordinator:coordinator
                                callbackURL:callbackURL
                                      error:error];
            });
        }];
    coordinator.session.presentationContextProvider = coordinator;
    // The handoff page is bound by an opaque, one-use transaction and does not
    // need browser cookies. Keep it isolated from the user's Safari session.
    coordinator.session.prefersEphemeralWebBrowserSession = YES;
    self.active = coordinator;
    dispatch_async(dispatch_get_main_queue(), ^{
        if (![coordinator.session start]) {
            [weakSelf finishCoordinator:coordinator
                            callbackURL:nil
                                  error:[NSError
                                    errorWithDomain:ASWebAuthenticationSessionErrorDomain
                                               code:ASWebAuthenticationSessionErrorCodePresentationContextNotProvided
                                           userInfo:nil]];
        }
    });
}

@end


static MatrixPasskeyBrowserHandler *matrixPasskeyBrowserHandler(void) {
    static MatrixPasskeyBrowserHandler *handler;
    static dispatch_once_t once;
    dispatch_once(&once, ^{ handler = [[MatrixPasskeyBrowserHandler alloc] init]; });
    return handler;
}

@implementation MatrixPasskeyCoordinator

- (ASPresentationAnchor)presentationAnchorForAuthorizationController:
    (__unused ASAuthorizationController *)controller {
    return matrixPasskeyWindow();
}

- (void)authorizationController:(__unused ASAuthorizationController *)controller
    didCompleteWithAuthorization:(ASAuthorization *)authorization {
    id credential = authorization.credential;
    NSDictionary *response = nil;
    NSData *credentialID = nil;

    if (@available(iOS 15.0, *)) {
        if ([self.action isEqualToString:@"create"] &&
            [credential isKindOfClass:ASAuthorizationPlatformPublicKeyCredentialRegistration.class]) {
            id<ASAuthorizationPublicKeyCredentialRegistration> registration = credential;
            if (registration.rawAttestationObject != nil) {
                credentialID = registration.credentialID;
                response = @{
                    @"clientDataJSON": matrixBase64Url(registration.rawClientDataJSON),
                    @"attestationObject": matrixBase64Url(registration.rawAttestationObject),
                };
            }
        } else if ([self.action isEqualToString:@"assert"] &&
                   [credential isKindOfClass:ASAuthorizationPlatformPublicKeyCredentialAssertion.class]) {
            id<ASAuthorizationPublicKeyCredentialAssertion> assertion = credential;
            credentialID = assertion.credentialID;
            response = @{
                @"clientDataJSON": matrixBase64Url(assertion.rawClientDataJSON),
                @"authenticatorData": matrixBase64Url(assertion.rawAuthenticatorData),
                @"signature": matrixBase64Url(assertion.signature),
                @"userHandle": assertion.userID.length > 0
                    ? matrixBase64Url(assertion.userID)
                    : NSNull.null,
            };
        }
    }

    if (credentialID.length == 0 || response == nil) {
        [self.owner finishCoordinator:self reply:matrixFailure(
            @"invalid_response",
            @"The system returned an invalid Passkey credential."
        )];
        return;
    }
    NSString *identifier = matrixBase64Url(credentialID);
    [self.owner finishCoordinator:self reply:@{
        @"ok": @YES,
        @"credential": @{
            @"id": identifier,
            @"rawId": identifier,
            @"type": @"public-key",
            @"response": response,
            @"clientExtensionResults": @{},
        },
    }];
}

- (void)authorizationController:(__unused ASAuthorizationController *)controller
    didCompleteWithError:(NSError *)error {
    NSString *code = @"native_failure";
    NSString *message = @"Native Passkey verification failed.";
    BOOL notInteractive = NO;
    if (@available(iOS 15.0, *)) {
        notInteractive = error.code == ASAuthorizationErrorNotInteractive;
    }
    if ([error.domain isEqualToString:ASAuthorizationErrorDomain]) {
        if (error.code == ASAuthorizationErrorCanceled) {
            code = @"cancelled";
            message = @"Passkey verification was cancelled.";
        } else if (error.code == ASAuthorizationErrorNotHandled || notInteractive) {
            code = @"not_configured";
            message = @"This app signature is not configured for Matrix Passkeys.";
        } else if (error.code == ASAuthorizationErrorInvalidResponse) {
            code = @"invalid_response";
            message = @"The system returned an invalid Passkey response.";
        }
    }
    [self.owner finishCoordinator:self reply:matrixFailure(code, message)];
}

@end


@implementation MatrixPasskeyHandler

- (void)finishCoordinator:(MatrixPasskeyCoordinator *)coordinator
                    reply:(NSDictionary *)reply {
    if (coordinator == nil || coordinator != self.active) return;
    MatrixPasskeyReply callback = coordinator.reply;
    coordinator.reply = nil;
    coordinator.controller = nil;
    self.active = nil;
    if (callback != nil) callback(reply, nil);
}

- (void)userContentController:(__unused WKUserContentController *)userContentController
      didReceiveScriptMessage:(WKScriptMessage *)message
                  replyHandler:(MatrixPasskeyReply)replyHandler {
    // Only the main frame may ask for Passkeys (req-n9s002).
    if (!message.frameInfo.isMainFrame ||
        ![message.body isKindOfClass:NSDictionary.class]) {
        replyHandler(matrixFailure(@"invalid_request", @"Invalid native Passkey request."), nil);
        return;
    }
    NSDictionary *body = message.body;
    NSString *action = [body[@"action"] isKindOfClass:NSString.class]
        ? body[@"action"] : @"";
    NSString *rpID = [body[@"rp_id"] isKindOfClass:NSString.class]
        ? body[@"rp_id"] : @"";
    BOOL configured = matrixConfiguredForRelyingParty(rpID) &&
        matrixMessageMatchesRelyingParty(message, rpID);

    if ([action isEqualToString:@"capabilities"]) {
        BOOL available = NO;
        if (@available(iOS 15.0, *)) available = configured;
        replyHandler(@{ @"ok": @YES, @"available": @(available) }, nil);
        return;
    }
    if (!configured) {
        replyHandler(matrixFailure(
            @"not_configured",
            @"This app signature is not configured for Matrix Passkeys."
        ), nil);
        return;
    }
    if (@available(iOS 15.0, *)) {
        if (self.active != nil) {
            replyHandler(matrixFailure(
                @"busy",
                @"Another Passkey request is already active."
            ), nil);
            return;
        }
        NSDictionary *options = [body[@"public_key"] isKindOfClass:NSDictionary.class]
            ? body[@"public_key"] : nil;
        NSData *challenge = matrixDecodeBase64Url(options[@"challenge"]);
        if (options == nil || challenge.length == 0) {
            replyHandler(matrixFailure(
                @"invalid_request",
                @"Matrix provided an invalid Passkey challenge."
            ), nil);
            return;
        }

        ASAuthorizationPlatformPublicKeyCredentialProvider *provider =
            [[ASAuthorizationPlatformPublicKeyCredentialProvider alloc]
                initWithRelyingPartyIdentifier:rpID];
        ASAuthorizationRequest *request = nil;
        if ([action isEqualToString:@"create"]) {
            NSDictionary *user = [options[@"user"] isKindOfClass:NSDictionary.class]
                ? options[@"user"] : nil;
            NSString *name = [user[@"name"] isKindOfClass:NSString.class]
                ? user[@"name"] : nil;
            NSData *userID = matrixDecodeBase64Url(user[@"id"]);
            if (name.length == 0 || userID.length == 0) {
                replyHandler(matrixFailure(
                    @"invalid_request",
                    @"Matrix provided invalid Passkey user data."
                ), nil);
                return;
            }
            ASAuthorizationPlatformPublicKeyCredentialRegistrationRequest *registration =
                [provider createCredentialRegistrationRequestWithChallenge:challenge
                                                                       name:name
                                                                     userID:userID];
            if ([user[@"displayName"] isKindOfClass:NSString.class]) {
                registration.displayName = user[@"displayName"];
            }
            registration.userVerificationPreference = matrixUserVerification(
                options[@"authenticatorSelection"][@"userVerification"]
            );
            registration.attestationPreference =
                ASAuthorizationPublicKeyCredentialAttestationKindNone;
            if (@available(iOS 17.4, *)) {
                registration.excludedCredentials = matrixCredentialDescriptors(
                    options[@"excludeCredentials"]
                );
            }
            request = registration;
        } else if ([action isEqualToString:@"assert"]) {
            ASAuthorizationPlatformPublicKeyCredentialAssertionRequest *assertion =
                [provider createCredentialAssertionRequestWithChallenge:challenge];
            assertion.userVerificationPreference = matrixUserVerification(
                options[@"userVerification"]
            );
            assertion.allowedCredentials = matrixCredentialDescriptors(
                options[@"allowCredentials"]
            );
            request = assertion;
        } else {
            replyHandler(matrixFailure(@"invalid_request", @"Unknown Passkey action."), nil);
            return;
        }

        MatrixPasskeyCoordinator *coordinator = [[MatrixPasskeyCoordinator alloc] init];
        coordinator.action = action;
        coordinator.reply = replyHandler;
        coordinator.owner = self;
        coordinator.controller = [[ASAuthorizationController alloc]
            initWithAuthorizationRequests:@[request]];
        coordinator.controller.delegate = coordinator;
        coordinator.controller.presentationContextProvider = coordinator;
        self.active = coordinator;
        dispatch_async(dispatch_get_main_queue(), ^{
            [coordinator.controller performRequests];
        });
        return;
    }
    replyHandler(matrixFailure(
        @"unsupported_os",
        @"This version of iOS does not support native Passkeys."
    ), nil);
}

@end


static MatrixPasskeyHandler *matrixPasskeyHandler(void) {
    static MatrixPasskeyHandler *handler;
    static dispatch_once_t once;
    dispatch_once(&once, ^{ handler = [[MatrixPasskeyHandler alloc] init]; });
    return handler;
}

__attribute__((constructor)) static void matrixInstallPasskeyBridge(void) {
    @autoreleasepool {
        Class cls = WKWebView.class;
        SEL selector = @selector(initWithFrame:configuration:);
        Method method = class_getInstanceMethod(cls, selector);
        if (method == nil) return;
        IMP predecessor = method_getImplementation(method);
        IMP replacement = imp_implementationWithBlock(
            ^WKWebView *(id receiver, CGRect frame, WKWebViewConfiguration *configuration) {
                @try {
                    WKUserContentController *controller =
                        configuration.userContentController;
                    if (controller == nil) {
                        controller = [[WKUserContentController alloc] init];
                        configuration.userContentController = controller;
                    }
                    if (@available(iOS 14.0, *)) {
                        [controller addScriptMessageHandlerWithReply:matrixPasskeyHandler()
                                                         contentWorld:WKContentWorld.pageWorld
                                                                 name:@"matrixPasskey"];
                        [controller addScriptMessageHandlerWithReply:
                            matrixPasskeyBrowserHandler()
                                                         contentWorld:WKContentWorld.pageWorld
                                                                 name:@"matrixPasskeyBrowser"];
                        NSString *source =
                            @"(function(){"
                             @"var host=Object.freeze({"
                             @"version:'1.0.0',capabilities:Object.freeze(['webauthn']),"
                             @"invoke:function(capability,request){try{"
                             @"if(capability!=='webauthn'){return Promise.reject(new Error('Unknown native capability'))}"
                             @"return window.webkit.messageHandlers.matrixPasskey.postMessage(request)"
                             @"}catch(error){return Promise.reject(error)}}});"
                             @"var passkey=function(request){try{"
                             @"return window.webkit.messageHandlers.matrixPasskey.postMessage(request)"
                             @"}catch(error){return Promise.reject(error)}};"
                             @"var openBrowser=function(url){try{"
                             @"return window.webkit.messageHandlers.matrixPasskeyBrowser."
                             @"postMessage({action:'open',url:url})"
                             @"}catch(error){return Promise.reject(error)}};"
                             @"var closeBrowser=function(){try{"
                             @"return window.webkit.messageHandlers.matrixPasskeyBrowser."
                             @"postMessage({action:'close'})"
                             @"}catch(error){return Promise.reject(error)}};"
                             @"window.__MATRIX_NATIVE_PLUGIN_HOST=host;"
                             @"window.__COWBOY_NATIVE_PLUGIN_HOST=host;"
                             @"window.__matrixNativePasskeyBridgeVersion=1;"
                             @"window.__cowboyNativePasskeyBridgeVersion=1;"
                             @"window.__matrixNativePasskey=passkey;"
                             @"window.__cowboyNativePasskey=passkey;"
                             @"window.__matrixPasskeyBrowserBridgeVersion=1;"
                             @"window.__cowboyPasskeyBrowserBridgeVersion=1;"
                             @"window.__matrixOpenPasskeyBrowser=openBrowser;"
                             @"window.__cowboyOpenPasskeyBrowser=openBrowser;"
                             @"window.__matrixClosePasskeyBrowser=closeBrowser;"
                             @"window.__cowboyClosePasskeyBrowser=closeBrowser;"
                             @"})();";
                        [controller addUserScript:[[WKUserScript alloc]
                            initWithSource:source
                            injectionTime:WKUserScriptInjectionTimeAtDocumentStart
                            forMainFrameOnly:YES]];
                    }
                } @catch (__unused NSException *exception) {
                }
                return ((WKWebView *(*)(id, SEL, CGRect, WKWebViewConfiguration *))predecessor)(
                    receiver,
                    selector,
                    frame,
                    configuration
                );
            }
        );
        method_setImplementation(method, replacement);
    }
}
