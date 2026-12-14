#import <AVFoundation/AVFoundation.h>
#import <CoreVideo/CoreVideo.h>
#import <Foundation/Foundation.h>
#include <math.h>
#include <stdbool.h>
#include <stdint.h>

// Main-thread-only adapter. The AVPlayer owns the clock and audio output;
// Raylib just copies the latest frame for that clock into a canvas texture.
@interface DrawMediaPlayer : NSObject
@property(nonatomic, strong) AVPlayer *player;
@property(nonatomic, strong) AVPlayerItem *item;
@property(nonatomic, strong) AVPlayerItemVideoOutput *video;
@end
@implementation DrawMediaPlayer
@end

void *draw_media_open(const char *path, bool with_video) {
    @autoreleasepool {
        NSString *file = [NSString stringWithUTF8String:path];
        if (!file) return NULL;
        DrawMediaPlayer *media = [DrawMediaPlayer new];
        media.item = [AVPlayerItem playerItemWithURL:[NSURL fileURLWithPath:file]];
        if (with_video) {
            media.video = [[AVPlayerItemVideoOutput alloc] initWithPixelBufferAttributes:@{
                (NSString *)kCVPixelBufferPixelFormatTypeKey: @(kCVPixelFormatType_32BGRA)
            }];
            media.video.suppressesPlayerRendering = YES;
            [media.item addOutput:media.video];
        }
        media.player = [AVPlayer playerWithPlayerItem:media.item];
        return (__bridge_retained void *)media;
    }
}

void draw_media_close(void *handle) {
    @autoreleasepool {
        DrawMediaPlayer *media = (__bridge_transfer DrawMediaPlayer *)handle;
        [media.player pause];
        [media.player replaceCurrentItemWithPlayerItem:nil];
    }
}

void draw_media_play(void *handle, bool play) {
    @autoreleasepool {
        DrawMediaPlayer *media = (__bridge DrawMediaPlayer *)handle;
        if (play) [media.player play];
        else [media.player pause];
    }
}

void draw_media_seek(void *handle, double seconds) {
    @autoreleasepool {
        DrawMediaPlayer *media = (__bridge DrawMediaPlayer *)handle;
        [media.player seekToTime:CMTimeMakeWithSeconds(seconds, 600)
                toleranceBefore:kCMTimeZero toleranceAfter:kCMTimeZero];
    }
}

int draw_media_time(void *handle, double *position, double *duration) {
    @autoreleasepool {
        DrawMediaPlayer *media = (__bridge DrawMediaPlayer *)handle;
        *position = CMTimeGetSeconds(media.player.currentTime);
        *duration = CMTimeGetSeconds(media.item.duration);
        if (media.item.status == AVPlayerItemStatusFailed || media.player.status == AVPlayerStatusFailed) return -1;
        return media.item.status == AVPlayerItemStatusReadyToPlay ? 1 : 0;
    }
}

// Write packed RGBA into Rust's reusable, bounded buffer. Keep the source
// aspect ratio and cap the preview upload at 1280x720 (or 720x1280).
bool draw_media_frame(void *handle, uint8_t *out, size_t capacity, int *out_w, int *out_h) {
    @autoreleasepool {
        DrawMediaPlayer *media = (__bridge DrawMediaPlayer *)handle;
        if (!media.video) return false;
        CMTime item_time = media.player.currentTime;
        if (![media.video hasNewPixelBufferForItemTime:item_time]) return false;
        CVPixelBufferRef pixel = [media.video copyPixelBufferForItemTime:item_time itemTimeForDisplay:NULL];
        if (!pixel) return false;
        bool copied = false;
        if (CVPixelBufferLockBaseAddress(pixel, kCVPixelBufferLock_ReadOnly) == kCVReturnSuccess) {
            size_t src_w = CVPixelBufferGetWidth(pixel), src_h = CVPixelBufferGetHeight(pixel);
            size_t stride = CVPixelBufferGetBytesPerRow(pixel);
            const uint8_t *src = CVPixelBufferGetBaseAddress(pixel);
            if (src && src_w && src_h && CVPixelBufferGetPixelFormatType(pixel) == kCVPixelFormatType_32BGRA) {
                double factor = fmin(1.0, fmin((src_w >= src_h ? 1280.0 : 720.0) / src_w,
                                             (src_w >= src_h ? 720.0 : 1280.0) / src_h));
                size_t w = fmax(1.0, floor(src_w * factor));
                size_t h = fmax(1.0, floor(src_h * factor));
                if (w * h * 4 <= capacity) {
                    for (size_t y = 0; y < h; y++) {
                        const uint8_t *row = src + (y * src_h / h) * stride;
                        for (size_t x = 0; x < w; x++) {
                            const uint8_t *p = row + (x * src_w / w) * 4;
                            uint8_t *dst = out + (y * w + x) * 4;
                            dst[0] = p[2]; dst[1] = p[1]; dst[2] = p[0]; dst[3] = 255;
                        }
                    }
                    *out_w = (int)w;
                    *out_h = (int)h;
                    copied = true;
                }
            }
            CVPixelBufferUnlockBaseAddress(pixel, kCVPixelBufferLock_ReadOnly);
        }
        CVPixelBufferRelease(pixel);
        return copied;
    }
}
