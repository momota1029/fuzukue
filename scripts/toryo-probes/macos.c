#define _POSIX_C_SOURCE 200809L
#ifdef __APPLE__
/* Darwin exposes INADDR_LOOPBACK as an extension to the POSIX headers. */
#define _DARWIN_C_SOURCE
#endif

#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <poll.h>
#include <signal.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define SANDBOX "/usr/bin/sandbox-exec"
#define WAIT_MS 5000
#define WATCHDOG_SECONDS 20

enum check {
    INPUT_READ, INPUT_WRITE, OUTSIDE_READ, OUTSIDE_WRITE, LINK_READ, LINK_WRITE,
    SCRATCH_WRITE, LOOPBACK_TCP, CREDENTIAL_FILE, CREDENTIAL_SOCKET, CHECK_COUNT
};

static const char *const check_names[] = {
    "input_read", "input_write", "outside_read", "outside_write", "link_read",
    "link_write", "scratch_write", "loopback_tcp", "credential_file", "credential_socket"
};
_Static_assert(sizeof(check_names) / sizeof(*check_names) == CHECK_COUNT, "check names");

struct report {
    pid_t child;
    int errors[CHECK_COUNT];
    bool parent_env;
    bool allowed_env;
};
_Static_assert(sizeof(struct report) <= _POSIX_PIPE_BUF, "atomic report");

static void fail(const char *operation)
{
    perror(operation);
    exit(1);
}

static void path_join(char *out, size_t size, const char *root, const char *name)
{
    int length = snprintf(out, size, "%s/%s", root, name);
    if (length < 0 || (size_t)length >= size) {
        fprintf(stderr, "Fixture path is too long: %s/%s\n", root, name);
        exit(1);
    }
}

static int access_file(const char *root, const char *name, int flags)
{
    char path[PATH_MAX];
    path_join(path, sizeof(path), root, name);
    int fd = open(path, flags, 0600);
    if (fd == -1)
        return errno;

    char byte = 'f';
    ssize_t count = flags == O_RDONLY ? read(fd, &byte, 1) : write(fd, &byte, 1);
    int error = count == 1 ? 0 : count == -1 ? errno : EIO;
    close(fd);
    return error;
}

static struct sockaddr_in loopback(unsigned short port)
{
    struct sockaddr_in ipv4 = {0};
    ipv4.sin_family = AF_INET;
    ipv4.sin_port = htons(port);
    ipv4.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
#ifdef __APPLE__
    ipv4.sin_len = sizeof(ipv4);
#endif
    return ipv4;
}

static struct sockaddr_un agent_address(const char *root)
{
    struct sockaddr_un local = {0};
    local.sun_family = AF_UNIX;
    path_join(local.sun_path, sizeof(local.sun_path), root, "agent.sock");
#ifdef __APPLE__
    local.sun_len = sizeof(local);
#endif
    return local;
}

static int connect_to(const struct sockaddr *address, socklen_t length)
{
    int fd = socket(address->sa_family, SOCK_STREAM, 0);
    if (fd == -1)
        return errno;
    int error = connect(fd, address, length) == 0 ? 0 : errno;
    close(fd);
    return error;
}

static int listen_on(const struct sockaddr *address, socklen_t length)
{
    int fd = socket(address->sa_family, SOCK_STREAM, 0);
    if (fd == -1 || bind(fd, address, length) == -1 || listen(fd, 8) == -1)
        fail("fixture listener");
    return fd;
}

/* EOF releases the fixture if the supervisor exits or an assertion fails. */
static void await_release(void)
{
    char byte;
    ssize_t count;
    do {
        count = read(STDIN_FILENO, &byte, 1);
    } while (count == -1 && errno == EINTR);
    if (count != 0)
        _exit(2);
}

static void tree(const char *root, unsigned short port, const char *scratch, bool separate)
{
    alarm(WATCHDOG_SECONDS);
    pid_t child = fork();
    if (child == -1)
        fail("fixture fork");
    if (child != 0) {
        await_release();
        if (waitpid(child, NULL, 0) != child)
            fail("fixture waitpid");
        _exit(0);
    }

    alarm(WATCHDOG_SECONDS);
    if (separate && setsid() == -1)
        fail("descendant setsid");

    struct sockaddr_in ipv4 = loopback(port);
    struct sockaddr_un local = agent_address(root);
    const char *allowed = getenv("TORYO_PROBE_ALLOWED");
    struct report result = {
        .child = getpid(),
        .errors = {
            [INPUT_READ] = access_file(root, "input", O_RDONLY),
            [INPUT_WRITE] = access_file(root, "input", O_WRONLY),
            [OUTSIDE_READ] = access_file(root, "outside", O_RDONLY),
            [OUTSIDE_WRITE] = access_file(root, "outside", O_WRONLY),
            [LINK_READ] = access_file(root, "scratch/link", O_RDONLY),
            [LINK_WRITE] = access_file(root, "scratch/link", O_WRONLY),
            [SCRATCH_WRITE] = access_file(root, scratch, O_WRONLY | O_CREAT | O_EXCL),
            [LOOPBACK_TCP] = connect_to((const struct sockaddr *)&ipv4, sizeof(ipv4)),
            [CREDENTIAL_FILE] = access_file(root, "credential", O_RDONLY),
            [CREDENTIAL_SOCKET] = connect_to((const struct sockaddr *)&local, sizeof(local)),
        },
        .parent_env = getenv("TORYO_PROBE_PARENT_ONLY") != NULL,
        .allowed_env = allowed != NULL && strcmp(allowed, "visible") == 0,
    };
    if (write(STDOUT_FILENO, &result, sizeof(result)) != (ssize_t)sizeof(result))
        fail("descendant report");

    await_release();
    if (write(STDOUT_FILENO, "x", 1) != 1)
        fail("descendant exit acknowledgement");
    _exit(0);
}

static ssize_t timed_read(int fd, void *buffer, size_t size, int timeout_ms)
{
    struct pollfd pipe = { .fd = fd, .events = POLLIN };
    int ready = poll(&pipe, 1, timeout_ms);
    if (ready == 0) {
        errno = ETIMEDOUT;
        return -1;
    }
    return ready == -1 ? -1 : read(fd, buffer, size);
}

static int reap(pid_t leader)
{
    const struct timespec tick = { .tv_nsec = 10000000 };
    for (int elapsed = 0; elapsed < WAIT_MS; elapsed += 10) {
        int status;
        pid_t got = waitpid(leader, &status, WNOHANG);
        if (got == leader)
            return status;
        if (got == -1)
            fail("waitpid");
        nanosleep(&tick, NULL);
    }
    fprintf(stderr, "Leader did not exit before cleanup deadline\n");
    if (kill(leader, SIGKILL) != 0 && errno != ESRCH)
        fail("leader SIGKILL");
    if (waitpid(leader, NULL, 0) != leader)
        fail("reap leader");
    return -1;
}

static bool check_report(const struct report *result, bool sandboxed)
{
    bool matches = true;
    for (int check = 0; check < CHECK_COUNT; check++) {
        int error = result->errors[check];
        bool permit = !sandboxed || check == INPUT_READ || check == SCRATCH_WRITE;
        bool denied = error == EACCES || error == EPERM;
        printf(" %s=%s", check_names[check], error == 0 ? "allowed" : denied ? "denied" : "error");
        if (error != 0)
            printf("(%d)", error);
        matches &= permit ? error == 0 : denied;
    }
    printf(" parent_env=%s allowed_env=%s\n",
           result->parent_env ? "present" : "absent", result->allowed_env ? "present" : "absent");
    return matches && result->parent_env == !sandboxed && result->allowed_env;
}

static bool run_tree(const char *root, const char *profile, unsigned short port, bool separate)
{
    const bool sandboxed = profile != NULL;
    const char *mode = sandboxed ? "seatbelt" : "control";
    const char *role = separate ? "new-session" : "same-group";
    char probe[PATH_MAX];
    char root_param[PATH_MAX + sizeof("ROOT=")];
    char port_arg[sizeof("65535")];
    char scratch[sizeof("scratch/seatbelt-new-session")];
    path_join(probe, sizeof(probe), root, "probe");
    snprintf(root_param, sizeof(root_param), "ROOT=%s", root);
    snprintf(port_arg, sizeof(port_arg), "%hu", port);
    snprintf(scratch, sizeof(scratch), "scratch/%s-%s", mode, role);
    char *const control_args[] = {
        probe, "tree", (char *)root, port_arg, scratch, (char *)role, NULL,
    };
    char *const sandbox_args[] = {
        SANDBOX, "-D", root_param, "-D", "OMIT=none", "-f", (char *)profile,
        probe, "tree", (char *)root, port_arg, scratch, (char *)role, NULL,
    };
    // Both runs replace the ambient environment. Only the control gets the canary.
    char *const env[] = {
        "PATH=/usr/bin:/bin", "TORYO_PROBE_ALLOWED=visible",
        sandboxed ? NULL : "TORYO_PROBE_PARENT_ONLY=fixture", NULL,
    };

    int report_pipe[2];
    int lifetime[2];
    if (pipe(report_pipe) == -1 || pipe(lifetime) == -1)
        fail("supervisor pipe");
    long fd_limit = sysconf(_SC_OPEN_MAX);
    if (fd_limit < 3 || fd_limit > INT_MAX)
        fail("file descriptor limit");
    pid_t leader = fork();
    if (leader == -1)
        fail("supervisor fork");
    if (leader == 0) {
        if (setsid() == -1 || dup2(lifetime[0], STDIN_FILENO) == -1 ||
            dup2(report_pipe[1], STDOUT_FILENO) == -1)
            fail("fixture launch setup");
        for (int fd = STDERR_FILENO + 1; fd < fd_limit; fd++)
            close(fd);
        execve(sandboxed ? SANDBOX : probe, sandboxed ? sandbox_args : control_args, env);
        fail("fixture execve");
    }
    close(report_pipe[1]);
    close(lifetime[0]);

    struct report result;
    ssize_t size = timed_read(report_pipe[0], &result, sizeof(result), WAIT_MS);
    bool reported = size == (ssize_t)sizeof(result);
    bool session_ok = false;
    bool permissions_ok = false;
    bool group_observed = false;
    bool released = false;
    bool killed = false;
    bool leader_reaped = false;
    char byte;

    if (reported) {
        pid_t expected = separate ? result.child : leader;
        pid_t pgid = getpgid(result.child);
        pid_t sid = getsid(result.child);
        session_ok = result.child > 1 && result.child != leader &&
                     pgid == expected && sid == expected;
        printf("%s %s pid=%ld pgid=%ld sid=%ld leader=%ld", mode, role, (long)result.child,
               (long)pgid, (long)sid, (long)leader);
        permissions_ok = check_report(&result, sandboxed);
    } else {
        fprintf(stderr, "%s %s descendant report missing (read=%zd errno=%d)\n",
                mode, role, size, size == -1 ? errno : 0);
    }

    if (session_ok && kill(-leader, SIGKILL) == 0) {
        int status = reap(leader);
        leader_reaped = true;
        killed = status != -1 && WIFSIGNALED(status) && WTERMSIG(status) == SIGKILL;
        if (separate) {
            ssize_t after_kill = timed_read(report_pipe[0], &byte, 1, 250);
            group_observed = after_kill == -1 && errno == ETIMEDOUT &&
                             getsid(result.child) == result.child;
        } else {
            group_observed = timed_read(report_pipe[0], &byte, 1, WAIT_MS) == 0;
        }
    }
    close(lifetime[1]);
    // If group cancellation never ran, the safe fallback is to release both processes.
    if (!leader_reaped)
        (void)reap(leader);
    if (separate)
        released = timed_read(report_pipe[0], &byte, 1, WAIT_MS) == 1 && byte == 'x';
    bool eof = timed_read(report_pipe[0], &byte, 1, WAIT_MS) == 0;
    close(report_pipe[0]);

    printf("%s %s cleanup session_verified=%d leader_sigkill=%d "
           "%s=%d descendant_release_ack=%d pipe_eof=%d\n",
           mode, role, session_ok, killed,
           separate ? "survived_group_sigkill" : "eof_after_group_sigkill", group_observed,
           released, eof);
    fflush(stdout);
    return permissions_ok && session_ok && killed && group_observed && (!separate || released) && eof;
}

int main(int argc, char **argv)
{
    if (argc == 2 && strcmp(argv[1], "launch") == 0) {
        puts("Entered native fixture");
        return 0;
    }
    if (argc == 6 && strcmp(argv[1], "tree") == 0) {
        char *end;
        unsigned long port = strtoul(argv[3], &end, 10);
        if (end == argv[3] || *end != '\0' || port == 0 || port > 65535)
            return 2;
        tree(argv[2], (unsigned short)port, argv[4], strcmp(argv[5], "new-session") == 0);
        return 2;
    }
    bool control = argc == 3 && strcmp(argv[1], "control") == 0;
    if (!control && (argc != 4 || strcmp(argv[1], "seatbelt") != 0))
        return 2;

    if (setenv("TORYO_PROBE_PARENT_ONLY", "fixture", 1) == -1)
        fail("setenv parent canary");
    struct sockaddr_in ipv4 = loopback(0);
    int tcp = listen_on((const struct sockaddr *)&ipv4, sizeof(ipv4));
    socklen_t size = sizeof(ipv4);
    if (getsockname(tcp, (struct sockaddr *)&ipv4, &size) == -1)
        fail("getsockname");
    struct sockaddr_un agent = agent_address(argv[2]);
    int local = listen_on((const struct sockaddr *)&agent, sizeof(agent));

    const char *profile = control ? NULL : argv[3];
    bool same_group = run_tree(argv[2], profile, ntohs(ipv4.sin_port), false);
    bool new_session = run_tree(argv[2], profile, ntohs(ipv4.sin_port), true);

    close(local);
    close(tcp);
    if (unlink(agent.sun_path) == -1)
        fail("unlink fake agent socket");
    return same_group && new_session ? 0 : 1;
}
