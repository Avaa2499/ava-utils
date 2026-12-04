/* Test fixture for the subset of the libmpv client API used by player. */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

struct event {
    int id, error;
    uint64_t reply_userdata;
    const void *data;
};

struct end_file {
    int reason, error;
    int64_t entry, insert;
    int count;
};

struct player {
    struct event event;
    struct end_file end;
    double start, position;
    int step, paused, mode;
};

void *mpv_create(void) {
    return calloc(1, sizeof(struct player));
}

int mpv_initialize(void *handle) {
    return handle ? 0 : -1;
}

void mpv_terminate_destroy(void *handle) {
    free(handle);
}

const char *mpv_error_string(int code) {
    return code == -2 ? "fake media decode error" : "fake command error";
}

int mpv_set_option_string(void *handle, const char *key, const char *value) {
    struct player *player = handle;
    if (strcmp(key, "start") == 0) {
        player->start = strtod(value, NULL);
        player->position = player->start;
    }
    if (strcmp(key, "pause") == 0) {
        player->paused = strcmp(value, "yes") == 0;
    }
    return 0;
}

int mpv_command(void *handle, const char *const *args) {
    struct player *player = handle;
    if (!args[1] || !args[2] || args[3]) return -1;
    if (strcmp(args[0], "set") == 0) {
        if (strcmp(args[1], "pause") != 0 || strcmp(args[2], "no") != 0) return -1;
        player->paused = 0;
        return 0;
    }
    if (strcmp(args[0], "sub-add") == 0) {
        if (!player->paused) return -1;
        if (strcmp(args[2], "select") != 0) return -1;
        FILE *file = fopen(args[1], "r");
        if (!file) return -1;
        int first = fgetc(file);
        fclose(file);
        return first == '!' ? -1 : 0;
    }
    if (strcmp(args[0], "loadfile") != 0 || strcmp(args[2], "replace") != 0) return -1;
    FILE *file = fopen(args[1], "r");
    if (!file) return -1;
    player->mode = fgetc(file);
    fclose(file);
    return player->mode == '!' ? -1 : 0;
}

int mpv_get_property(void *handle, const char *key, int format, void *value) {
    struct player *player = handle;
    if (format == 5 && strcmp(key, "time-pos") == 0) {
        *(double *)value = player->position;
    } else if (format == 5 && strcmp(key, "duration") == 0) {
        *(double *)value = 45.125;
    } else if (format == 3 && strcmp(key, "pause") == 0) {
        *(int *)value = player->paused;
    } else {
        return -1;
    }
    return 0;
}

const struct event *mpv_wait_event(void *handle, double timeout) {
    struct player *player = handle;
    (void)timeout;
    player->event.id = 0;
    if (player->mode == 'e') {
        player->end.reason = 4;
        player->end.error = -2;
        player->event.id = 7;
        player->event.data = &player->end;
        return &player->event;
    }
    if (player->mode == 'q') {
        player->event.id = 24;
        return &player->event;
    }
    switch (player->step++) {
    case 0: player->event.id = 8; break;
    case 1: player->event.id = 20; break; /* Initial seek to start time. */
    case 2: player->event.id = 21; break;
    case 3: player->position += 0.5; player->paused = 1; break;
    case 4: player->paused = 0; break;
    case 5: player->event.id = 20; break;
    case 6: player->position = 10.125; player->event.id = 21; break;
    default:
        player->end.reason = player->mode == 's' ? 2 : 0;
        player->event.id = 7;
        player->event.data = &player->end;
        break;
    }
    return &player->event;
}
