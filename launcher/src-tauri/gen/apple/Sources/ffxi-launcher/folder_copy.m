// iOS: a game folder copied in from wherever the player keeps one (Files: On My iPhone, iCloud Drive,
// a USB drive or SD card reader), as Android's FolderCopy.kt does. iOS lets an app read a folder
// outside its own only through the document picker, and only while it holds the folder's
// security-scoped access, so the folder is copied into the install's own folder (installs.rs), where
// the game reads it. lib.rs starts it (install_from_device) and reads how it goes from `status`
// (the same JSON as FolderCopy.kt's); `cancel` appearing stops it. A file already whole in the install
// is not copied again, so picking the same folder again carries on.

#import <UIKit/UIKit.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#include <sys/mount.h>

@interface XIFolderPick : NSObject <UIDocumentPickerDelegate>
@property(copy) NSString *dest, *status, *cancel;
@end

static XIFolderPick *g_pick; // the delegate, kept while the picker is up

static void write_status(NSString *path, NSDictionary *d)
{
    NSData *json = [NSJSONSerialization dataWithJSONObject:d options:0 error:nil];
    NSString *tmp = [path stringByAppendingString:@".tmp"];
    [json writeToFile:tmp atomically:NO];
    rename(tmp.fileSystemRepresentation, path.fileSystemRepresentation);
}

static NSDictionary *state(NSString *s, long long done, long long total, NSString *file, NSString *error, NSString *folder)
{
    return @{ @"state" : s, @"done" : @(done), @"total" : @(total), @"file" : file ?: @"", @"error" : error ?: @"", @"folder" : folder ?: @"" };
}

@implementation XIFolderPick

- (void)documentPickerWasCancelled:(UIDocumentPickerViewController *)controller
{
    write_status(self.status, state(@"cancelled", 0, 0, nil, nil, nil));
    g_pick = nil;
}

- (void)documentPicker:(UIDocumentPickerViewController *)controller didPickDocumentsAtURLs:(NSArray<NSURL *> *)urls
{
    NSURL *root = urls.firstObject;
    NSString *dest = self.dest, *status = self.status, *cancel = self.cancel;
    g_pick = nil;
    if (!root)
    {
        write_status(status, state(@"cancelled", 0, 0, nil, nil, nil));
        return;
    }
    BOOL scoped = [root startAccessingSecurityScopedResource];
    extern void xi_keep_awake(int on);
    xi_keep_awake(1);
    NSString *folder = root.lastPathComponent;
    write_status(status, state(@"copying", 0, 0, @"Looking through the folder", nil, folder));
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        NSFileManager *fm = [NSFileManager new];
        NSString *error = nil, *end = @"done";
        long long done = 0, total = 0;
        @try
        {
            // every file under the folder, with its path in it
            NSMutableArray<NSString *> *files = [NSMutableArray array];
            NSMutableArray<NSNumber *> *sizes = [NSMutableArray array];
            NSDirectoryEnumerator *e = [fm enumeratorAtURL:root
                                includingPropertiesForKeys:@[ NSURLIsDirectoryKey, NSURLFileSizeKey ]
                                                   options:0
                                              errorHandler:nil];
            BOOL has_main = NO;
            for (NSURL *u in e)
            {
                NSNumber *dir = nil, *size = nil;
                [u getResourceValue:&dir forKey:NSURLIsDirectoryKey error:nil];
                if (dir.boolValue)
                    continue;
                [u getResourceValue:&size forKey:NSURLFileSizeKey error:nil];
                NSString *rel = [u.path substringFromIndex:MIN(root.path.length + 1, u.path.length)];
                [files addObject:rel];
                [sizes addObject:size ?: @0];
                total += size.longLongValue;
                if ([u.lastPathComponent caseInsensitiveCompare:@"FFXiMain.dll"] == NSOrderedSame)
                    has_main = YES;
                if (files.count % 500 == 0)
                    write_status(status, state(@"copying", 0, 0, [NSString stringWithFormat:@"%lu files found", (unsigned long)files.count], nil, folder));
            }
            if (!has_main)
                @throw [NSException exceptionWithName:@"xi" reason:@"That folder has no FFXiMain.dll in it: pick the FINAL FANTASY XI folder (or one holding it)." userInfo:nil];
            [fm createDirectoryAtPath:dest withIntermediateDirectories:YES attributes:nil error:nil];
            long long left = 0;
            for (NSUInteger i = 0; i < files.count; ++i)
            {
                NSDictionary *a = [fm attributesOfItemAtPath:[dest stringByAppendingPathComponent:files[i]] error:nil];
                if (!a || [a fileSize] != sizes[i].unsignedLongLongValue)
                    left += sizes[i].longLongValue;
            }
            struct statfs fs;
            if (statfs(dest.fileSystemRepresentation, &fs) == 0 && (long long)fs.f_bavail * fs.f_bsize < left)
                @throw [NSException exceptionWithName:@"xi"
                                               reason:[NSString stringWithFormat:@"Not enough room: the copy needs %.1f GB more and this iPhone has %.1f GB free.",
                                                                                 left / 1e9, (double)fs.f_bavail * fs.f_bsize / 1e9]
                                             userInfo:nil];
            NSMutableData *buf = [NSMutableData dataWithLength:1 << 20];
            CFAbsoluteTime shown = 0;
            for (NSUInteger i = 0; i < files.count; ++i)
            {
                NSString *out = [dest stringByAppendingPathComponent:files[i]];
                NSDictionary *a = [fm attributesOfItemAtPath:out error:nil];
                if (a && [a fileSize] == sizes[i].unsignedLongLongValue)
                {
                    done += sizes[i].longLongValue;
                    continue;
                }
                [fm createDirectoryAtPath:out.stringByDeletingLastPathComponent withIntermediateDirectories:YES attributes:nil error:nil];
                NSString *part = [out stringByAppendingString:@".part"];
                NSInputStream *in = [NSInputStream inputStreamWithURL:[root URLByAppendingPathComponent:files[i]]];
                NSOutputStream *o = [NSOutputStream outputStreamToFileAtPath:part append:NO];
                [in open];
                [o open];
                for (;;)
                {
                    NSInteger n = [in read:buf.mutableBytes maxLength:buf.length];
                    if (n < 0)
                        @throw [NSException exceptionWithName:@"xi" reason:[NSString stringWithFormat:@"%@ could not be read", files[i]] userInfo:nil];
                    if (n == 0)
                        break;
                    if ([o write:buf.bytes maxLength:(NSUInteger)n] != n)
                        @throw [NSException exceptionWithName:@"xi" reason:[NSString stringWithFormat:@"%@ could not be written", out] userInfo:nil];
                    done += n;
                    CFAbsoluteTime now = CFAbsoluteTimeGetCurrent();
                    if (now - shown > 0.7)
                    {
                        shown = now;
                        if ([fm fileExistsAtPath:cancel])
                        {
                            end = @"cancelled";
                            @throw [NSException exceptionWithName:@"xi" reason:@"Stopped." userInfo:nil];
                        }
                        write_status(status, state(@"copying", done, total, files[i], nil, folder));
                    }
                }
                [in close];
                [o close];
                [fm removeItemAtPath:out error:nil];
                if (![fm moveItemAtPath:part toPath:out error:nil])
                    @throw [NSException exceptionWithName:@"xi" reason:[NSString stringWithFormat:@"%@ could not be written", out] userInfo:nil];
            }
        }
        @catch (NSException *x)
        {
            if (![end isEqualToString:@"cancelled"])
                end = @"failed";
            error = x.reason;
        }
        if (scoped)
            [root stopAccessingSecurityScopedResource];
        [fm removeItemAtPath:cancel error:nil];
        xi_keep_awake(0);
        write_status(status, state(end, [end isEqualToString:@"done"] ? total : done, total, nil, error, folder));
    });
}

@end

// installs.rs's install_from_device: the folder picker, then the copy
void xi_folder_copy(const char *dest, const char *status, const char *cancel)
{
    NSString *d = @(dest), *s = @(status), *c = @(cancel);
    dispatch_async(dispatch_get_main_queue(), ^{
        UIWindowScene *scene = nil;
        for (UIScene *sc in UIApplication.sharedApplication.connectedScenes)
            if ([sc isKindOfClass:UIWindowScene.class])
                scene = (UIWindowScene *)sc;
        UIViewController *top = scene.keyWindow.rootViewController;
        while (top.presentedViewController)
            top = top.presentedViewController;
        if (!top)
        {
            write_status(s, state(@"failed", 0, 0, nil, @"No window to show the folder picker in.", nil));
            return;
        }
        g_pick = [XIFolderPick new];
        g_pick.dest = d, g_pick.status = s, g_pick.cancel = c;
        UIDocumentPickerViewController *p = [[UIDocumentPickerViewController alloc] initForOpeningContentTypes:@[ UTTypeFolder ]];
        p.delegate = g_pick;
        p.allowsMultipleSelection = NO;
        [top presentViewController:p animated:YES completion:nil];
    });
}

// ---- one file picked (the signing certificate): copied by the picker into the app's tmp folder, its
// path given to `done` (NULL when cancelled), on the main thread ----

typedef void (*xi_picked)(void *ctx, const char *path);

@interface XIFilePick : NSObject <UIDocumentPickerDelegate>
@property xi_picked done;
@property void *ctx;
@end

static XIFilePick *g_file; // the delegate, kept while the picker is up

@implementation XIFilePick
- (void)documentPickerWasCancelled:(UIDocumentPickerViewController *)controller
{
    self.done(self.ctx, NULL);
    g_file = nil;
}
- (void)documentPicker:(UIDocumentPickerViewController *)controller didPickDocumentsAtURLs:(NSArray<NSURL *> *)urls
{
    NSURL *u = urls.firstObject;
    self.done(self.ctx, u ? u.path.fileSystemRepresentation : NULL);
    g_file = nil;
}
@end

void xi_pick_file(const char *extension, xi_picked done, void *ctx)
{
    NSString *ext = extension ? @(extension) : nil;
    dispatch_async(dispatch_get_main_queue(), ^{
        UIWindowScene *scene = nil;
        for (UIScene *sc in UIApplication.sharedApplication.connectedScenes)
            if ([sc isKindOfClass:UIWindowScene.class])
                scene = (UIWindowScene *)sc;
        UIViewController *top = scene.keyWindow.rootViewController;
        while (top.presentedViewController)
            top = top.presentedViewController;
        if (!top)
        {
            done(ctx, NULL);
            return;
        }
        NSMutableArray<UTType *> *types = [NSMutableArray array];
        UTType *t = ext ? [UTType typeWithFilenameExtension:ext] : nil;
        if (t)
            [types addObject:t];
        [types addObject:UTTypeData];
        g_file = [XIFilePick new];
        g_file.done = done, g_file.ctx = ctx;
        UIDocumentPickerViewController *p = [[UIDocumentPickerViewController alloc] initForOpeningContentTypes:types asCopy:YES];
        p.delegate = g_file;
        [top presentViewController:p animated:YES completion:nil];
    });
}

// ---- the screen kept on while a long job runs (an install, making the game): iOS suspends an app whose
// screen locks, and with it the job. Counted: on while any is running ----

void xi_keep_awake(int on)
{
    static int jobs;
    dispatch_async(dispatch_get_main_queue(), ^{
        jobs += on ? 1 : -1;
        if (jobs < 0)
            jobs = 0;
        UIApplication.sharedApplication.idleTimerDisabled = jobs > 0;
    });
}
