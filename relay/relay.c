// Runs on the phone, started over adb, so that Tapline can tell which app a connection
// belongs to. It needs no root and installs nothing: the adb shell user may read the
// connection table, which lists the user id of every app.
//
//   tapline-relay <listen port> <upstream port>
//
// Each connection to 127.0.0.1:<listen port> is copied to 127.0.0.1:<upstream port>, which
// adb leads to the computer, after 16 bytes naming the app: "TAPLINE:" and its uid in hex.
// It ends when its standard input closes, that is, when Tapline or the cable goes away.

#define _GNU_SOURCE
#include <arpa/inet.h>
#include <errno.h>
#include <netinet/tcp.h>
#include <pthread.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>
#include <sys/socket.h>
#include <unistd.h>

static int listen_port, upstream_port;

static struct sockaddr_in local(int port) {
    struct sockaddr_in a = {.sin_family = AF_INET, .sin_port = htons(port)};
    a.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    return a;
}

// Finds the app's end of the connection: from its port to ours, on loopback.
// Java sockets are IPv6 with a mapped address, so both tables are searched.
static unsigned uid_of(int client_port) {
    static const char *tables[] = {"/proc/net/tcp6", "/proc/net/tcp"};
    for (int t = 0; t < 2; t++) {
        FILE *f = fopen(tables[t], "re");
        if (!f) continue;
        char line[512], from[40], to[40];
        unsigned from_port, to_port, state, uid;
        while (fgets(line, sizeof line, f)) {
            if (sscanf(line, " %*d: %39[0-9A-Fa-f]:%x %39[0-9A-Fa-f]:%x %x %*x:%*x %*x:%*x %*x %u",
                       from, &from_port, to, &to_port, &state, &uid) != 6) continue;
            size_t n = strlen(to);
            if ((int)from_port == client_port && (int)to_port == listen_port && state == 1 &&
                n >= 8 && !strcasecmp(to + n - 8, "0100007F")) {
                fclose(f);
                return uid;
            }
        }
        fclose(f);
    }
    return 0xffffffffu;
}

static int write_all(int fd, const char *p, size_t n) {
    while (n) {
        ssize_t w = write(fd, p, n);
        if (w < 0 && errno == EINTR) continue;
        if (w <= 0) return -1;
        p += w;
        n -= w;
    }
    return 0;
}

// Copies until the sender is done, then passes on just that, so half-closed connections work.
static void copy(int from, int to) {
    char buf[32 * 1024];
    for (;;) {
        ssize_t n = read(from, buf, sizeof buf);
        if (n < 0 && errno == EINTR) continue;
        if (n == 0) {
            shutdown(to, SHUT_WR);
            return;
        }
        if (n < 0 || write_all(to, buf, n)) {
            shutdown(from, SHUT_RDWR);
            shutdown(to, SHUT_RDWR);
            return;
        }
    }
}

struct pair { int client, up; };

static void *back(void *arg) {
    struct pair *p = arg;
    copy(p->up, p->client);
    return NULL;
}

static void *handle(void *arg) {
    struct pair p = {(int)(long)arg, -1};
    struct sockaddr_in peer, up = local(upstream_port);
    socklen_t len = sizeof peer;
    int one = 1;
    pthread_t other;
    char head[17];
    if (!getpeername(p.client, (struct sockaddr *)&peer, &len) &&
        (p.up = socket(AF_INET, SOCK_STREAM | SOCK_CLOEXEC, 0)) >= 0 &&
        !connect(p.up, (struct sockaddr *)&up, sizeof up)) {
        setsockopt(p.client, IPPROTO_TCP, TCP_NODELAY, &one, sizeof one);
        setsockopt(p.up, IPPROTO_TCP, TCP_NODELAY, &one, sizeof one);
        snprintf(head, sizeof head, "TAPLINE:%08x", uid_of(ntohs(peer.sin_port)));
        if (!write_all(p.up, head, 16) && !pthread_create(&other, NULL, back, &p)) {
            copy(p.client, p.up);
            pthread_join(other, NULL);
        }
    }
    if (p.up >= 0) close(p.up);
    close(p.client);
    return NULL;
}

static void *watch_stdin(void *arg) {
    char c[64];
    ssize_t n;
    while ((n = read(0, c, sizeof c)) > 0 || (n < 0 && errno == EINTR)) {}
    exit(0);
    return arg;
}

int main(int argc, char **argv) {
    if (argc != 3 || !(listen_port = atoi(argv[1])) || !(upstream_port = atoi(argv[2]))) {
        puts("usage: tapline-relay <listen port> <upstream port>");
        return 2;
    }
    if (access("/proc/net/tcp", R_OK) && access("/proc/net/tcp6", R_OK)) {
        puts("this device does not let adb see which app a connection belongs to");
        return 1;
    }
    signal(SIGPIPE, SIG_IGN);
    struct rlimit files;
    if (!getrlimit(RLIMIT_NOFILE, &files)) {
        files.rlim_cur = files.rlim_max;
        setrlimit(RLIMIT_NOFILE, &files);
    }
    int s = socket(AF_INET, SOCK_STREAM | SOCK_CLOEXEC, 0), one = 1;
    setsockopt(s, SOL_SOCKET, SO_REUSEADDR, &one, sizeof one);
    struct sockaddr_in a = local(listen_port);
    // adb may need a moment to let go of the port.
    for (int i = 0; bind(s, (struct sockaddr *)&a, sizeof a) || listen(s, 128); i++) {
        if (i == 30) {
            printf("port %d: %s\n", listen_port, strerror(errno));
            return 1;
        }
        usleep(100 * 1000);
    }
    pthread_attr_t small;
    pthread_attr_init(&small);
    pthread_attr_setdetachstate(&small, PTHREAD_CREATE_DETACHED);
    pthread_t t;
    if (pthread_create(&t, &small, watch_stdin, NULL)) return 1;
    puts("ready");
    fflush(stdout);
    for (;;) {
        int c = accept4(s, NULL, NULL, SOCK_CLOEXEC);
        if (c < 0) {
            usleep(20 * 1000);
        } else if (pthread_create(&t, &small, handle, (void *)(long)c)) {
            close(c);
        }
    }
}
