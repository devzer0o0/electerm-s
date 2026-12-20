#import <LocalAuthentication/LocalAuthentication.h>

// Policy selection, credentials and biometric enrollment stay with macOS.
// LAContext replies on a private queue, including when called from the UI.
int electerm_authorize(void) {
    @autoreleasepool {
        LAContext *context = [LAContext new];
        LAPolicy policy = LAPolicyDeviceOwnerAuthentication;
        if (![context canEvaluatePolicy:policy error:NULL]) return -1;
        dispatch_semaphore_t done = dispatch_semaphore_create(0);
        __block int granted = 0;
        [context evaluatePolicy:policy
                localizedReason:@"允许 Electerm S 在这台 Mac 上使用已保存的连接凭据和登录脚本。授权后将记住此选择。"
                          reply:^(BOOL success, NSError * __unused error) {
            granted = success ? 1 : 0;
            dispatch_semaphore_signal(done);
        }];
        dispatch_semaphore_wait(done, DISPATCH_TIME_FOREVER);
        return granted;
    }
}
