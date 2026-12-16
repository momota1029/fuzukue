// Build on macOS with clang -O2 -fobjc-arc -framework Foundation.
// A single snapshot of the active Dev manifest supplies both ID and hash.
// Rehash on every launch, including when Fuzukue switches versions.
#import <Foundation/Foundation.h>
#include <CommonCrypto/CommonDigest.h>
#include <fcntl.h>
#include <sys/stat.h>
#include <sys/mman.h>
#include <unistd.h>

static BOOL hexString(id value, NSUInteger length) {
    if (![value isKindOfClass:NSString.class] || [value length] != length) return NO;
    for (NSUInteger i = 0; i < length; i++) {
        unichar c = [value characterAtIndex:i];
        if (!((c >= '0' && c <= '9') || (c >= 'a' && c <= 'f'))) return NO;
    }
    return YES;
}

static int launch(int argc, char **argv) {
    NSString *name = NSProcessInfo.processInfo.arguments.firstObject;
    if (!name.isAbsolutePath) return 1;
    NSString *base = name.stringByDeletingLastPathComponent;
    int dir = open(base.fileSystemRepresentation, O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_DIRECTORY);
    if (dir < 0) return 1;
    int manifest = openat(dir, "versions.json", O_RDONLY | O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK);
    struct stat st;
    if (manifest < 0 || fstat(manifest, &st) || !S_ISREG(st.st_mode) ||
        st.st_size < 1 || st.st_size > 1048576) return 1;
    NSData *data = [[[NSFileHandle alloc] initWithFileDescriptor:manifest closeOnDealloc:YES]
                    readDataOfLength:(NSUInteger)st.st_size];
    if (data.length != (NSUInteger)st.st_size) return 1;
    id state = [NSJSONSerialization JSONObjectWithData:data options:0 error:nil];
    if (![state isKindOfClass:NSDictionary.class]) return 1;
    id version = state[@"current"];
    if (![version isKindOfClass:NSDictionary.class] ||
        ![version[@"hashes"] isKindOfClass:NSDictionary.class]) return 1;
    // Never guess from the files on disk or fall back if the active CLI fails.
    id marker = version[@"method_cli"];
    NSString *tool;
    if ([marker isEqual:@"fuzukue-server"]) {
        if (version[@"hashes"][@"secretaire"]) return 1;
        tool = @"fuzukue-server";
    } else if (!marker || marker == (__bridge id)kCFBooleanTrue) {
        tool = @"secretaire"; // Rollback to a standalone CLI, including pre-marker builds.
    } else {
        return 1;
    }
    NSString *key = version[@"id"], *expected = version[@"hashes"][tool];
    if (!hexString(key,32) || !hexString(expected,64)) return 1;
    int release = openat(dir, key.UTF8String, O_RDONLY | O_NOFOLLOW | O_CLOEXEC | O_DIRECTORY);
    if (release < 0) return 1;
    int fd = openat(release, tool.UTF8String, O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK);
    if (fd < 0 || fstat(fd,&st) || !S_ISREG(st.st_mode) ||
        st.st_size <= 0 || st.st_size > UINT32_MAX) return 1;
    void *mapped = mmap(NULL, st.st_size, PROT_READ, MAP_PRIVATE, fd, 0);
    if (mapped == MAP_FAILED) return 1;
    unsigned char digest[CC_SHA256_DIGEST_LENGTH];
    CC_SHA256(mapped, (CC_LONG)st.st_size, digest);
    munmap(mapped,st.st_size);
    char hex[65];
    for (int i = 0; i < 32; i++) snprintf(hex+2*i,3,"%02x",digest[i]);
    if (strcmp(hex, expected.UTF8String)) {
        fputs("Dev binary hash mismatch\n",stderr);
        return 1;
    }
    NSString *path = [[base stringByAppendingPathComponent:key] stringByAppendingPathComponent:tool];
    struct stat live;
    if (lstat(path.fileSystemRepresentation,&live) || live.st_dev!=st.st_dev ||
        live.st_ino!=st.st_ino || live.st_size!=st.st_size ||
        live.st_mtimespec.tv_sec!=st.st_mtimespec.tv_sec ||
        live.st_mtimespec.tv_nsec!=st.st_mtimespec.tv_nsec) return 1;
    char **args = calloc((size_t)argc+2,sizeof(char *));
    if (!args) return 1;
    args[0]=(char *)path.fileSystemRepresentation;
    args[1]="research-harness";
    for (int i=1;i<argc;i++) args[i+1]=argv[i];
    execv(args[0],args);
    return 1;
}

int main(int argc, char **argv) {
    @autoreleasepool {
        int result=launch(argc,argv);
        fputs("Cannot verify or launch Fuzukue Dev research CLI\n",stderr);
        return result;
    }
}
