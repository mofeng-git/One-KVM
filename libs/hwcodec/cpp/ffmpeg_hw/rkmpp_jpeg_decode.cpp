#include <rockchip/mpp_buffer.h>
#include <rockchip/mpp_frame.h>
#include <rockchip/mpp_packet.h>
#include <rockchip/mpp_task.h>
#include <rockchip/rk_mpi.h>

#include <cstddef>
#include <cstdint>
#include <cstring>
#include <new>

namespace {

class JpegDecoder {
public:
    JpegDecoder(uint32_t width, uint32_t height) : width_(width), height_(height) {}

    ~JpegDecoder() {
        // Destroy the context first, including any task still holding our buffers.
        if (ctx_) mpp_destroy(ctx_);
        if (packet_) mpp_packet_deinit(&packet_);
        if (frame_) mpp_frame_deinit(&frame_);
        if (input_) mpp_buffer_put(input_);
        if (output_) mpp_buffer_put(output_);
        if (group_) mpp_buffer_group_put(group_);
    }

    bool init() {
        const size_t aligned_width = (width_ + 63) & ~size_t{63};
        const size_t aligned_height = (height_ + 63) & ~size_t{63};
        return mpp_create(&ctx_, &api_) == MPP_OK &&
               mpp_init(ctx_, MPP_CTX_DEC, MPP_VIDEO_CodingMJPEG) == MPP_OK &&
               mpp_buffer_group_get_internal(&group_, MPP_BUFFER_TYPE_DRM) == MPP_OK &&
               mpp_buffer_get(group_, &output_, aligned_width * aligned_height * 4) == MPP_OK &&
               mpp_frame_init(&frame_) == MPP_OK;
    }

    const char *decode(const uint8_t *jpeg, size_t len, uint8_t *nv12) {
        if (!usable_) return "MPP JPEG task is unusable after a queue error";
        if (len > aligned_input_size_) {
            if (packet_) mpp_packet_deinit(&packet_);
            if (input_) mpp_buffer_put(input_);
            input_ = nullptr;
            aligned_input_size_ = 0;
            // MPP's bitstream reader also reads aligned padding after the JPEG.
            const size_t capacity = ((len + 255) & ~size_t{255}) + 256;
            if (mpp_buffer_get(group_, &input_, capacity) != MPP_OK ||
                mpp_packet_init_with_buffer(&packet_, input_) != MPP_OK)
                return "MPP JPEG input allocation failed";
            aligned_input_size_ = capacity - 256;
        }

        auto *input = static_cast<uint8_t *>(mpp_buffer_get_ptr(input_));
        if (!input || mpp_buffer_sync_begin(input_) != MPP_OK)
            return "MPP JPEG input buffer mapping failed";
        std::memcpy(input, jpeg, len);
        const size_t padding = ((len + 255) & ~size_t{255}) + 256 - len;
        std::memset(input + len, 0, padding);
        if (mpp_buffer_sync_end(input_) != MPP_OK)
            return "MPP JPEG input buffer sync failed";
        mpp_packet_set_pos(packet_, input);
        mpp_packet_set_length(packet_, len);
        mpp_frame_set_buffer(frame_, output_);
        mpp_frame_set_errinfo(frame_, 0);
        mpp_frame_set_discard(frame_, 0);

        // Use the JPEG task interface, which supplies one DMA packet and one
        // output frame per job, including on the RK3399 VDPU2 driver.
        constexpr auto timeout = static_cast<MppPollType>(250);
        MppTask task = nullptr;
        MppFrame decoded = nullptr;
        usable_ = false;
        if (api_->poll(ctx_, MPP_PORT_INPUT, timeout) != MPP_OK ||
            api_->dequeue(ctx_, MPP_PORT_INPUT, &task) != MPP_OK || !task)
            return "MPP JPEG input queue timed out";
        if (mpp_task_meta_set_packet(task, KEY_INPUT_PACKET, packet_) != MPP_OK ||
            mpp_task_meta_set_frame(task, KEY_OUTPUT_FRAME, frame_) != MPP_OK ||
            api_->enqueue(ctx_, MPP_PORT_INPUT, task) != MPP_OK)
            return "MPP JPEG submission failed";

        task = nullptr;
        if (api_->poll(ctx_, MPP_PORT_OUTPUT, timeout) != MPP_OK ||
            api_->dequeue(ctx_, MPP_PORT_OUTPUT, &task) != MPP_OK || !task)
            return "MPP JPEG output queue timed out";
        const auto status = mpp_task_meta_get_frame(task, KEY_OUTPUT_FRAME, &decoded);
        if (api_->enqueue(ctx_, MPP_PORT_OUTPUT, task) != MPP_OK)
            return "MPP JPEG output queue failed";
        usable_ = true;

        if (status != MPP_OK || decoded != frame_ || mpp_frame_get_errinfo(decoded) ||
            mpp_frame_get_discard(decoded) || mpp_frame_get_info_change(decoded) ||
            mpp_frame_get_width(decoded) != width_ || mpp_frame_get_height(decoded) != height_)
            return "MPP JPEG rejected the frame";
        return copy_nv12(nv12);
    }

private:
    const char *copy_nv12(uint8_t *nv12) const {
        const auto format = mpp_frame_get_fmt(frame_);
        const bool nv16 = format == MPP_FMT_YUV422SP;
        if (format != MPP_FMT_YUV420SP && !nv16)
            return "unsupported MPP JPEG output format";

        const size_t stride = mpp_frame_get_hor_stride(frame_);
        const size_t rows = mpp_frame_get_ver_stride(frame_);
        const size_t chroma_offset = stride * rows;
        const size_t chroma_rows = nv16 ? height_ : height_ / 2;
        if (stride < width_ || rows < height_ ||
            chroma_offset + stride * chroma_rows > mpp_buffer_get_size(output_))
            return "invalid MPP JPEG output layout";

        auto *src = static_cast<const uint8_t *>(mpp_buffer_get_ptr(output_));
        if (!src || mpp_buffer_sync_ro_begin(output_) != MPP_OK)
            return "MPP JPEG output buffer mapping failed";
        for (size_t row = 0; row < height_; ++row)
            std::memcpy(nv12 + row * width_, src + row * stride, width_);

        auto *uv = nv12 + size_t{width_} * height_;
        src += chroma_offset;
        for (size_t row = 0; row < height_ / 2; ++row) {
            auto *dst = uv + row * width_;
            if (nv16) {
                const auto *top = src + row * 2 * stride;
                const auto *bottom = top + stride;
                for (size_t x = 0; x < width_; ++x)
                    dst[x] = (top[x] + bottom[x] + 1) / 2;
            } else {
                std::memcpy(dst, src + row * stride, width_);
            }
        }
        return mpp_buffer_sync_ro_end(output_) == MPP_OK
                   ? nullptr : "MPP JPEG output buffer sync failed";
    }

    uint32_t width_;
    uint32_t height_;
    MppCtx ctx_ = nullptr;
    MppApi *api_ = nullptr;
    MppBufferGroup group_ = nullptr;
    MppBuffer input_ = nullptr;
    MppBuffer output_ = nullptr;
    MppPacket packet_ = nullptr;
    MppFrame frame_ = nullptr;
    size_t aligned_input_size_ = 0;
    bool usable_ = true;
};

} // namespace

extern "C" void *rkmpp_jpeg_decoder_new(uint32_t width, uint32_t height) {
    auto *decoder = new (std::nothrow) JpegDecoder(width, height);
    if (decoder && decoder->init()) return decoder;
    delete decoder;
    return nullptr;
}

extern "C" const char *rkmpp_jpeg_decoder_decode(void *decoder, const uint8_t *jpeg,
                                                size_t len, uint8_t *nv12) {
    return static_cast<JpegDecoder *>(decoder)->decode(jpeg, len, nv12);
}

extern "C" void rkmpp_jpeg_decoder_free(void *decoder) {
    delete static_cast<JpegDecoder *>(decoder);
}
