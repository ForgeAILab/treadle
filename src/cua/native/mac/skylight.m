#import <Foundation/Foundation.h>
#import <CoreGraphics/CoreGraphics.h>
#import <objc/message.h>
#import <objc/runtime.h>
#include <dlfcn.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

typedef void (*Post)(pid_t, CGEventRef);
typedef int32_t (*Record)(CGEventRef, void *, uint32_t);
typedef void (*Authenticate)(CGEventRef, id);
typedef void (*WindowLocation)(CGEventRef, double, double);
static Post post_event;
static Record copy_record;
static Authenticate set_authentication;
static WindowLocation set_window_location;
static pthread_once_t once = PTHREAD_ONCE_INIT;
static void load_api(void) {
    void *library = dlopen("/System/Library/PrivateFrameworks/SkyLight.framework/SkyLight", RTLD_LAZY | RTLD_LOCAL);
    if (!library) return;
    post_event = (Post)dlsym(library, "SLEventPostToPid");
    copy_record = (Record)dlsym(library, "SLEventGetEventRecord");
    set_authentication = (Authenticate)dlsym(library, "SLEventSetAuthenticationMessage");
    set_window_location = (WindowLocation)dlsym(library, "CGEventSetWindowLocation");
}
static BOOL record_abi(Method method) {
    char *encoding = method_copyArgumentType(method, 2);
    if (!encoding) return NO;
    uint64_t hash = UINT64_C(14695981039346656037);
    for (const unsigned char *p = (unsigned char *)encoding; *p; ++p) {
        hash = (hash ^ *p) * UINT64_C(1099511628211);
    }
    free(encoding);
    // This 248-byte ABI is pinned by the native fixture. The SPI asserts on
    // a wrong record size; unknown encodings must skip it, never guess a size.
    return hash == UINT64_C(0x05de507b61bb88e1);
}

bool treadle_cua_skylight_post(pid_t pid, CGEventRef event, double x, double y, bool position, char *error, size_t capacity) {
    pthread_once(&once, load_api);
    if (!post_event) { snprintf(error, capacity, "SkyLight event delivery is unavailable"); return false; }
    @autoreleasepool {
        id message = nil;
        BOOL owned = NO;
        @try {
            if (position) {
                if (!set_window_location) { snprintf(error, capacity, "window-relative event delivery is unavailable"); return false; }
                set_window_location(event, x, y);
            }
            CGEventType type = CGEventGetType(event);
            if (type == kCGEventKeyDown || type == kCGEventKeyUp || type == kCGEventFlagsChanged) {
                Class cls = NSClassFromString(@"SLSEventAuthenticationMessage");
                SEL factory = sel_registerName("messageWithEventRecord:pid:version:");
                Method method = cls ? class_getClassMethod(cls, factory) : NULL;
                SEL initializer = sel_registerName("initWithEventRecord:pid:version:");
                if (!method && cls) method = class_getInstanceMethod(cls, initializer);
                if (!method || !copy_record || !set_authentication || !record_abi(method)) {
                    snprintf(error, capacity, "unsupported SkyLight authentication or event-record ABI");
                    return false;
                }
                uint64_t record[31] = {0};
                if (copy_record(event, record, (uint32_t)sizeof(record)) != 0) {
                    snprintf(error, capacity, "cannot copy SkyLight event record"); return false;
                }
                typedef id (*Factory)(id, SEL, void *, int32_t, uint32_t);
                if (class_getClassMethod(cls, factory)) {
                    message = ((Factory)objc_msgSend)(cls, factory, record, pid, 0);
                } else {
                    id instance = [(id)cls alloc];
                    message = ((Factory)objc_msgSend)(instance, initializer, record, pid, 0);
                    owned = YES;
                }
                if (!message) { snprintf(error, capacity, "cannot construct SkyLight authentication"); return false; }
                set_authentication(event, message);
            }
            post_event(pid, event);
            return true;
        } @catch (id exception) {
            snprintf(error, capacity, "SkyLight exception: %s", [[exception description] UTF8String]);
            return false;
        } @finally {
            if (owned) [message release];
        }
    }
}
