// Captures libtest output from apps opened through the simulator's launcher.
#import <Foundation/Foundation.h>
#include <fcntl.h>
#include <stdio.h>
#include <unistd.h>

__attribute__((constructor))
static void redirect_test_output(void) {
    @autoreleasepool {
        NSString *folder = [NSHomeDirectory() stringByAppendingPathComponent:@"Documents"];
        [[NSFileManager defaultManager] createDirectoryAtPath:folder
                                  withIntermediateDirectories:YES attributes:nil error:NULL];
        NSString *log = [folder stringByAppendingPathComponent:@"engine-tests.log"];
        int fd = open(log.fileSystemRepresentation, O_WRONLY | O_CREAT | O_TRUNC, 0600);
        if (fd < 0) {
            perror("Open engine-tests.log");
            return;
        }
        (void) dup2(fd, STDOUT_FILENO);
        (void) dup2(fd, STDERR_FILENO);
        if (fd > STDERR_FILENO) {
            close(fd);
        }
        setvbuf(stdout, NULL, _IOLBF, 0);
        setvbuf(stderr, NULL, _IONBF, 0);
        fprintf(stderr, "Spiteroom simulator tests started.\n");
    }
}
