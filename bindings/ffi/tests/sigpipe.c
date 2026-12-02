/* Standalone Linux/Android C host: Rust main's SIGPIPE policy must not hide a
 * library failure. /proc identifies our own worker and its blocked pipe writer. */
#define _GNU_SOURCE
#include "vst_audio.h"
#include <dirent.h>
#include <errno.h>
#include <pthread.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/syscall.h>
#include <sys/types.h>
#include <time.h>
#include <unistd.h>

#define REQUIRE(condition) do { \
    if (!(condition)) { \
        fprintf(stderr, "check failed at line %d: %s (errno=%d)\n", \
                __LINE__, #condition, errno); \
        abort(); \
    } \
} while (0)

static void pause_ms(void) {
    struct timespec delay = {0, 1000000};
    nanosleep(&delay, NULL);
}

static int process_state(pid_t pid, pid_t *parent, char *state) {
    char path[96], text[4096];
    snprintf(path, sizeof(path), "/proc/%ld/stat", (long)pid);
    FILE *file = fopen(path, "r");
    if (!file) return 0;
    char *line = fgets(text, sizeof(text), file);
    fclose(file);
    if (!line) return 0;
    char *end = strrchr(text, ')');
    long value;
    if (!end || sscanf(end + 1, " %c %ld", state, &value) != 2) return 0;
    *parent = (pid_t)value;
    return 1;
}

static pid_t worker_child(const char *worker) {
    DIR *directory = opendir("/proc");
    REQUIRE(directory != NULL);
    pid_t found = 0;
    struct dirent *entry;
    while ((entry = readdir(directory)) != NULL) {
        char *end;
        long number = strtol(entry->d_name, &end, 10);
        if (*end || number <= 0) continue;
        pid_t parent;
        char state;
        if (!process_state((pid_t)number, &parent, &state) || parent != getpid()) continue;
        char path[96], command[4096];
        snprintf(path, sizeof(path), "/proc/%ld/cmdline", number);
        FILE *file = fopen(path, "r");
        if (!file) continue;
        size_t length = fread(command, 1, sizeof(command) - 1, file);
        fclose(file);
        command[length] = 0;
        if (strcmp(command, worker) == 0) {
            REQUIRE(found == 0);
            found = (pid_t)number;
        }
    }
    closedir(directory);
    REQUIRE(found > 0);
    return found;
}

struct kill_request {
    pid_t worker;
    unsigned iteration;
    int observed_write;
};

static void *kill_blocked_writer(void *argument) {
    struct kill_request *request = argument;
    /* A large RestoreState frame fills the pipe while the worker is hung.
     * Observe the actual host thread in write(2), then remove its only reader.
     * This fixes the interleaving instead of relying on repeated scheduling luck. */
    for (unsigned attempt = 0; attempt < 5000; ++attempt) {
        DIR *directory = opendir("/proc/self/task");
        REQUIRE(directory != NULL);
        struct dirent *entry;
        while ((entry = readdir(directory)) != NULL) {
            char *end;
            long tid = strtol(entry->d_name, &end, 10);
            if (*end || tid <= 0) continue;
            char path[128], text[1024];
            snprintf(path, sizeof(path), "/proc/self/task/%ld/syscall", tid);
            FILE *file = fopen(path, "r");
            if (!file) continue;
            char *line = fgets(text, sizeof(text), file);
            fclose(file);
            long call;
            unsigned long fd, buffer, count;
            if (!line || sscanf(text, "%ld %lx %lx %lx", &call, &fd, &buffer, &count) != 4
                || call != SYS_write || count < 128 * 1024) continue;
            snprintf(path, sizeof(path), "/proc/self/fd/%lu", fd);
            ssize_t length = readlink(path, text, sizeof(text) - 1);
            if (length < 0) continue;
            text[length] = 0;
            if (strncmp(text, "pipe:[", 6) != 0) continue;
            fprintf(stderr, "SIGPIPE_PROBE iteration=%u writer_tid=%ld write_fd=%lu bytes=%lu %s; killing worker=%ld\n",
                    request->iteration, tid, fd, count, text, (long)request->worker);
            request->observed_write = 1;
            closedir(directory);
            REQUIRE(kill(request->worker, SIGKILL) == 0);
            return NULL;
        }
        closedir(directory);
        pause_ms();
    }
    /* Do not strand a hung child if /proc inspection is unavailable. */
    REQUIRE(kill(request->worker, SIGKILL) == 0);
    fprintf(stderr, "SIGPIPE_PROBE could not observe the blocked writer\n");
    return NULL;
}

static void check_signal_state(const sigset_t *original) {
    struct sigaction disposition;
    REQUIRE(sigaction(SIGPIPE, NULL, &disposition) == 0);
    REQUIRE(disposition.sa_handler == SIG_DFL);
    sigset_t pending, mask;
    REQUIRE(sigpending(&pending) == 0);
    REQUIRE(sigismember(&pending, SIGPIPE) == 0);
    REQUIRE(pthread_sigmask(SIG_SETMASK, NULL, &mask) == 0);
    for (int signal = 1; signal < NSIG; ++signal)
        REQUIRE(sigismember(original, signal) == sigismember(&mask, signal));
}

int main(void) {
    struct sigaction disposition;
    memset(&disposition, 0, sizeof(disposition));
    disposition.sa_handler = SIG_DFL;
    REQUIRE(sigemptyset(&disposition.sa_mask) == 0);
    REQUIRE(sigaction(SIGPIPE, &disposition, NULL) == 0);
    sigset_t pipe_signal, original;
    REQUIRE(sigemptyset(&pipe_signal) == 0);
    REQUIRE(sigaddset(&pipe_signal, SIGPIPE) == 0);
    REQUIRE(pthread_sigmask(SIG_UNBLOCK, &pipe_signal, NULL) == 0);
    REQUIRE(pthread_sigmask(SIG_SETMASK, NULL, &original) == 0);
    check_signal_state(&original);

    const char *worker = getenv("VST_AUDIO_WORKER");
    const char *fixture = getenv("VST_AUDIO_TEST_VST2");
    REQUIRE(worker != NULL && fixture != NULL);
    const size_t state_length = 512 * 1024;
    uint8_t *state = calloc(state_length, 1);
    REQUIRE(state != NULL);
    state[0] = 1;
    unsigned checks = 0;
    for (unsigned iteration = 0; iteration < 32; ++iteration) {
        VstaHost *host = NULL;
        VstaPlugin *plugin = NULL;
        VstaBlocks *blocks = NULL;
        REQUIRE(vsta_host_new((const uint8_t *)worker, strlen(worker), &host) == VSTA_OK);
        REQUIRE(vsta_host_load(host, (const uint8_t *)fixture, strlen(fixture),
            VSTA_PLUGIN_FORMAT_VST2, NULL, 48000, 240, VSTA_SAMPLE_FORMAT_F32,
            10000, &plugin, 0) == VSTA_OK);
        REQUIRE(vsta_plugin_take_blocks(plugin, &blocks) == VSTA_OK);
        struct kill_request request = {worker_child(worker), iteration, 0};
        /* Fixture mode 5 hangs its main thread inside state restore. Fill the
         * reader's bounded queue too, so it stops draining the control pipe. */
        const uint8_t hang[] = {1, 5};
        REQUIRE(vsta_plugin_restore_state(plugin, hang, sizeof(hang), 20) == VSTA_REQUEST_TIMEOUT);
        for (unsigned queued = 0; queued < 16; ++queued)
            REQUIRE(vsta_plugin_set_parameter(plugin, 0, 0.5, 1) == VSTA_REQUEST_TIMEOUT);
        pthread_t killer;
        REQUIRE(pthread_create(&killer, NULL, kill_blocked_writer, &request) == 0);
        int status = vsta_plugin_restore_state(plugin, state, state_length, 1000);
        REQUIRE(status > VSTA_OK && status < VSTA_PANIC);
        REQUIRE(pthread_join(killer, NULL) == 0);
        REQUIRE(request.observed_write);
        for (unsigned repeat = 0; repeat < 8; ++repeat) {
            status = vsta_plugin_restore_state(plugin, state, 2, 1000);
            REQUIRE(status > VSTA_OK && status < VSTA_PANIC);
            status = vsta_plugin_set_parameter(plugin, 0, 0.5, 1000);
            REQUIRE(status > VSTA_OK && status < VSTA_PANIC);
            VstaBlocksInfo info;
            REQUIRE(vsta_blocks_info(blocks, &info) == VSTA_OK);
            checks += 3;
        }
        vsta_blocks_free(blocks);
        vsta_plugin_free(plugin);
        vsta_host_free(host);
        check_signal_state(&original);
    }
    free(state);
    check_signal_state(&original);
    printf("SIGPIPE_PROBE passed: 32 load/kill cycles, %u post-kill checks; SIG_DFL, caller mask unchanged, no pending SIGPIPE\n", checks);
    return 0;
}
